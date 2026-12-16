# Custom agents (PR 1a) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Everywhere Maya asks for an agent, the user can pick a built-in agent or a custom one (a shell command such as `claude-max`, plus its kind), and Maya launches it through the user's interactive shell for new sessions, the brain and one-off runs.

**Architecture:** A custom agent is saved per machine in `config.json`. A new `Program` type stands for "how to start this agent": a binary (today's path, unchanged) or a shell command run through `$SHELL -ic` (Git Bash on Windows) behind a start marker. Every launch path (terminal shell line, brain process, one-off run) takes a `Program` instead of a binary path. The web UI gets one shared agent `<select>` with a "Custom…" entry that opens a small form.

**Tech Stack:** Rust (maya-core, src-tauri), TypeScript + vitest (src/), Tauri commands.

**Spec:** `docs/superpowers/specs/2026-12-16-routines-design.md`, §1 and "Build order" (PR 1a).

**Not in this PR (1b):** Resume's picker and resuming custom agents' sessions, and showing sessions of custom Claude agents that use their own config folder.

## Global Constraints

- Custom agent kinds: Claude Code, Codex, Grok, Kiro, Antigravity. Never OpenCode or Other.
- Built-in agents launch exactly as today: same binary lookup, same shell line, same args.
- Custom agents are per machine (in that machine's `~/.claude/maya/config.json`); a phone never creates one.
- Unix wrapper: `<shell> -ic '<script>' maya-agent <args…>`, where the script prints the start marker line, then runs `<command> "$@"`. Windows: the same through Git Bash (`launch::git_bash()`).
- Start marker line: `MAYA-AGENT-START`. Output before it is discarded.
- The user's shell: `$SHELL` if absolute and it exists, else `launch::LOGIN_SHELL` (same rule as `user_path::get`, `core/src/user_path.rs:73-74`).
- UI wording says "this machine", never "this Mac".
- Repaint with `morph` / `keepEqualChildren` from `src/morph.ts`, never `replaceChildren` (CLAUDE.md lore).
- Buttons that wait on the backend use the pending spinners; a per-row action's `data-pending` name carries the row's key (`custom-agent-delete:<id>`).
- Tests: Unix-only Rust tests gated `#[cfg(all(test, unix))]` or `#[cfg(unix)]`; compare paths by component; read a `<select>`'s value with `options[selectedIndex]` in jsdom; no `.at()` in TS.
- Run `pnpm ear:build` once before the first `cargo test`.
- The repo is not rustfmt-clean: check formatting and clippy only on lines this branch changes.
- Version: minor bump from `main`'s version with `sh scripts/set-version.sh`, and a `RELEASE_NOTES.md` section, in one `chore(release): <version>` commit.

## Review Focus

- **Shell start-up text.** The user's interactive shell prints a line before the agent runs (the Mac printed `Restored session: …`). Maya must still parse the agent's output: one-off replies, the brain's stream-json, the config-folder probe. Tested in Tasks 2, 3, 4 and 5 with an rc that echoes a line.
- **An alias that doesn't exist on this machine.** Saving `claude-nope` must fail with "claude-nope is not a command in your shell on this machine.", not save an agent that never starts. Tested in Task 3.
- **Quotes in the command.** `claude-max --append-system-prompt 'it'"'"'s'` must reach the shell intact inside the single-quoted `-ic` script. Tested in Task 2.
- **A deleted custom agent still referenced.** The brain's `agentCustom` or a New session pick naming an id that is gone: deleting the brain's agent is refused; a start with a stale id fails with "That custom agent no longer exists on this machine." Tested in Tasks 6 and 7.
- **A remote machine on an older Maya.** Starting a custom agent on a machine without the `custom-agents` capability must be refused, not started as the built-in. Tested in Task 6.

---

## File Structure

- Create `core/src/custom_agent.rs`: the `CustomAgent` type, its label, normalising and ids, add/remove on a `Config`, the command check and the config-folder probe.
- Create `core/src/program.rs`: `Program` (binary or shell), building a `Command`, the terminal shell line, the start marker, and `program_for`.
- Modify `core/src/config.rs`: `custom_agents`, `agent_custom`, `brain_custom()`, `brain_program()`; generalise `assign_tool_ids`.
- Modify `core/src/launch.rs`: `LaunchOptions.custom`; `session_command` and `oneshot_text` take a `Program`.
- Modify `core/src/brain/driver.rs`, `stdio.rs`, `opencode_drv.rs`, the driver tests that set `l.binary`; `src-tauri/src/brain_app.rs`, `brain_route.rs`.
- Modify `core/src/actions.rs`, `core/src/net/{protocol,routing}.rs`, `src-tauri/src/lib.rs` (commands), and the one-off callers (`brain_ask.rs`, `work_app.rs`, `work_items_app.rs`, `core/src/asks.rs`, `core/src/interpreter.rs`).
- Create `src/agent-picker.ts`, `src/custom-agent-form.ts` (+ tests). Modify `src/types.ts`, `src/newsession.ts`, `src/settings.ts`, `src/firstrun.ts`.

---

### Task 1: Custom agents in the config

**Files:**
- Create: `core/src/custom_agent.rs` (register in `core/src/lib.rs`)
- Modify: `core/src/config.rs` (`Config` near `agent` at :193-201; `assign_tool_ids` at :638; `normalize_work_items` at :930; tests)
- Modify: `src/types.ts` (Config type, near `agent`)

**Interfaces:**
- Produces (Rust):
  - `pub struct CustomAgent { pub id: String, pub command: String, pub kind: Harness, #[serde(default, skip_serializing_if = "Option::is_none")] pub config_dir: Option<String> }`, camelCase, `Clone, Debug, PartialEq, Serialize, Deserialize, Default`.
  - `pub const KINDS: [Harness; 5]` = ClaudeCode, Codex, Grok, Kiro, Antigravity.
  - `impl CustomAgent { pub fn label(&self) -> String }` → `"claude-max · Claude Code"` (command, " · ", `launch::label(kind)`).
  - `Config.custom_agents: Vec<CustomAgent>` (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`), `Config.agent_custom: Option<String>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`).
  - `Config::custom_agent(&self, id: &str) -> Option<&CustomAgent>`; `Config::brain_custom(&self) -> Option<&CustomAgent>` (the agent named by `agent_custom`, only when its kind equals `brain()`).
  - `Config::normalize_custom_agents(&mut self, now_ms: u64)`: trims `command`, drops entries with an empty command or a kind not in `KINDS`, assigns ids, and clears `agent_custom` when it names no remaining agent. Called from `set_config` next to `normalize_work_items`.
  - `fn assign_ids(ids: Vec<&mut String>, prefix: &str, now_ms: u64)`: `assign_tool_ids`' algorithm with the prefix as a parameter; `assign_tool_ids` calls it with `"custom-"`, custom agents with `"agent-"`.
- Produces (TS): `export interface CustomAgent { id: string; command: string; kind: Harness; configDir?: string }`; `Config.customAgents?: CustomAgent[]`, `Config.agentCustom?: string`.

- [ ] **Step 1: Write the failing tests** in `config.rs` tests:
  - `custom_agents_default_to_none_and_round_trip_in_camel_case`: a config JSON without the keys loads with `custom_agents` empty and `agent_custom` None; one with `{"customAgents":[{"id":"agent-1","command":"claude-max","kind":"claude-code","configDir":"/h/.claude-max"}],"agentCustom":"agent-1"}` round-trips with those exact keys.
  - `normalize_custom_agents_trims_drops_and_numbers`: entries `" claude-max "` (ClaudeCode, id ""), `""` (Codex), `"oc"` (OpenCode), `"grok-w"` (Grok, id "agent-7"), `"x"` (Kiro, id "agent-7") with `now_ms = 100` → three left: `"claude-max"` with id `"agent-101"`, `"grok-w"` keeps `"agent-7"`, `"x"` gets `"agent-102"`.
  - `a_new_custom_agent_never_takes_an_id_used_before`: mirror `a_new_tool_never_takes_an_id_used_before` (:1094) with the `agent-` prefix.
  - `agent_custom_is_cleared_when_its_agent_is_gone` and `brain_custom_needs_the_same_kind`: `agent_custom = "agent-1"` with agent-1 of kind Codex while `agent = ClaudeCode` → `brain_custom()` is None.
  - `label_names_command_and_kind`: `"claude-max · Claude Code"`.
  - The existing CustomTool tests still pass unchanged.
- [ ] **Step 2:** `cargo test -p maya-core --lib config::` → the new tests FAIL to compile.
- [ ] **Step 3:** Implement the types, fields and functions above; call `normalize_custom_agents(now)` in `set_config` (`src-tauri/src/lib.rs:2265`) beside `normalize_work_items`; add the TS types.
- [ ] **Step 4:** `cargo test -p maya-core --lib config::` → PASS; `pnpm exec tsc --noEmit` → no errors.
- [ ] **Step 5: Commit** `feat: keep custom agents in the config`.

### Task 2: `Program`, how an agent is started

**Files:**
- Create: `core/src/program.rs` (register in `core/src/lib.rs`)
- Test: inline `#[cfg(all(test, unix))] mod tests`

**Interfaces:**
- Consumes: `CustomAgent` (Task 1); `launch::{find_binary, binary_name, shell_single_quote, git_bash, LOGIN_SHELL}`.
- Produces:
  - `pub const START: &str = "MAYA-AGENT-START";`
  - `#[derive(Clone, Debug, PartialEq)] pub enum Program { Binary(PathBuf), Shell { shell: PathBuf, command: String } }`
  - `pub fn user_shell() -> PathBuf`, the shell rule in Global Constraints.
  - `pub fn program_for(agent: Harness, custom: Option<&CustomAgent>) -> Result<Program, String>`: custom → `Shell { shell: user_shell() (Git Bash on Windows, else Err("Custom agents need Git Bash on Windows.")), command }`; none → `Binary(find_binary(agent)?)`.
  - `impl Program { pub fn command(&self) -> std::process::Command }`: Binary → `crate::command(path)`; Shell → `crate::command(shell)` with args `["-ic", script, "maya-agent"]`, where script = `printf '%s\n' MAYA-AGENT-START; <command> "$@"`. Callers append the agent's args with `.args(..)`. On Unix the child gets its own process group (`process_group(0)`), as `user_path::probe` does, so a kill ends the agent too.
  - `pub fn shell_line(&self, agent: Harness) -> String`: the program part of a terminal shell line. Binary → today's text (`"kiro-cli chat"` for Kiro, else `binary_name(agent)`). Shell → `<quoted shell> -ic <quoted script> maya-agent`, plus `" chat"` for Kiro. In a terminal no marker is printed (script is just `<command> "$@"`).
  - `pub fn after_start(&self, output: &str) -> &str`: Binary → `output`; Shell → the text after the first `MAYA-AGENT-START\n` line (empty if none).
  - `pub fn kill_tree(child: &mut Child)`: kills the process group on Unix (`libc::killpg`), `child.kill()` elsewhere; waits.

- [ ] **Step 1: Write the failing tests** (each writes a temp `HOME` with a `.bashrc` and uses `/bin/bash` as the shell):
  - `a_shell_program_runs_an_alias_with_its_args`: `.bashrc` has `echo noise; alias agent-x='printf "%s|" '` → `Program::Shell{shell:"/bin/bash", command:"agent-x"}.command().args(["a b","c"])` output, through `after_start`, equals `"a b|c|"`.
  - `start_up_text_before_the_marker_is_dropped`: the `noise` line does not appear in `after_start`.
  - `quotes_in_the_command_survive`: command `printf "%s;" 'it'"'"'s'` → output `"it's;"`.
  - `the_terminal_line_for_a_binary_is_unchanged`: `Program::Binary("/x/claude".into()).shell_line(Harness::ClaudeCode) == "claude"`, Kiro → `"kiro-cli chat"`.
  - `the_terminal_line_for_a_shell_runs_it_interactive`: `Shell{"/bin/zsh","claude-max"}.shell_line(ClaudeCode) == "'/bin/zsh' -ic 'claude-max \"$@\"' maya-agent"`; Kiro ends with `" maya-agent chat"`.
  - `kill_tree_ends_the_agent_too`: a shell program running `sleep 30` is killed by `kill_tree` and no `sleep` with its pid's group survives (check with `kill(-pgid, 0)` failing).
- [ ] **Step 2:** `cargo test -p maya-core --lib program::` → FAIL (module missing).
- [ ] **Step 3:** Implement `program.rs` as specified.
- [ ] **Step 4:** `cargo test -p maya-core --lib program::` → PASS.
- [ ] **Step 5: Commit** `feat: start an agent from a binary or a shell command`.

### Task 3: Checking a command, and finding a Claude agent's config folder

**Files:**
- Modify: `core/src/custom_agent.rs`

**Interfaces:**
- Consumes: `Program`, `user_shell` (Task 2).
- Produces:
  - `pub fn check_command(shell: &Path, command: &str, timeout: Duration) -> Result<(), String>`: runs `type -- <first word>` in `shell -ic`; Err(`"<word> is not a command in your shell on this machine."`) when it fails; Err(`"Your shell did not answer in time."`) on timeout. Kills the process group at the end.
  - `pub fn probe_config_dir(shell: &Path, command: &str, timeout: Duration) -> Option<String>`: runs in `shell -ic` the script `claude() { printf 'MAYA-DIR:%s\n' "${CLAUDE_CONFIG_DIR-}"; }; <command> --version`, reads up to the `MAYA-DIR:` line, kills the group. Returns the value when non-empty, else None. `--version` makes a command that bypasses the function (`command claude`, an absolute path) print a version and exit rather than open a session.
  - `pub fn add(config: &mut Config, command: &str, kind: Harness, config_dir: Option<String>, now_ms: u64) -> Result<CustomAgent, String>`: Err(`"Pick what kind of agent it is."`) for a kind not in `KINDS`; Err(`"That command is already saved."`) for a duplicate command; pushes, normalises, returns the saved agent with its id.
  - `pub fn remove(config: &mut Config, id: &str) -> Result<(), String>`: Err(`"Maya's brain uses this agent. Pick another brain agent first."`) when `agent_custom == Some(id)`.
  - `pub const SHELL_TIMEOUT: Duration = Duration::from_secs(10);`

- [ ] **Step 1: Write the failing tests** (Unix-gated, temp `HOME` + `/bin/bash`):
  - `check_command_accepts_an_alias_and_refuses_an_unknown_word`: `.bashrc` `alias claude-max='true'` → Ok; `"claude-nope --x"` → the exact Err above with `claude-nope`.
  - `the_probe_reads_claude_config_dir_from_an_env_prefix_alias`: `.bashrc` `echo hi; alias claude-max='CLAUDE_CONFIG_DIR=$HOME/.claude-max claude'` → `Some("<home>/.claude-max")`.
  - `the_probe_gives_none_without_the_variable`: `alias claude-plain='claude'` → None.
  - `add_refuses_opencode_and_duplicates`, `add_returns_the_agent_with_its_new_id`, `remove_refuses_the_brains_agent`.
- [ ] **Step 2:** `cargo test -p maya-core --lib custom_agent::` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p maya-core --lib custom_agent::` → PASS.
- [ ] **Step 5: Commit** `feat: check a custom agent's command and find its Claude config folder`.

### Task 4: One-off runs take a `Program`

**Files:**
- Modify: `core/src/launch.rs:646-684` (`classify`, `oneshot_text`), `core/src/config.rs`, `core/src/actions.rs:767-773`, `src-tauri/src/brain_ask.rs:36`, `src-tauri/src/work_app.rs:924`, `src-tauri/src/work_items_app.rs:413`, `core/src/asks.rs:116`, `core/src/interpreter.rs:616`.

**Interfaces:**
- Consumes: `Program`, `program_for` (Task 2); `Config::brain_custom` (Task 1).
- Produces:
  - `pub fn oneshot_text(agent: Harness, program: &Program, model: Option<&str>, prompt: &str, cwd: &Path, timeout: Duration) -> Option<String>`: `program.command().args(oneshot_args(..))`, timeout ends it with `program::kill_tree`, and `final_text(agent, program.after_start(stdout))`.
  - `pub fn classify(agent: Harness, program: &Program, …)` (same params otherwise).
  - `Config::brain_program(&self) -> Result<Program, String>` = `program_for(self.brain(), self.brain_custom())`.
  - Every caller listed above gets its program from `config.brain_program()` in place of `find_binary(brain)`. `asks.rs` and `interpreter.rs` build their command with `program.command().args(oneshot_args(..))` and read output through `after_start`.

- [ ] **Step 1: Write the failing test** in `launch.rs` tests (Unix-gated): `oneshot_text_reads_a_shell_programs_reply_after_the_marker`: a fake Claude script (`crate::test_script::write`) that prints a valid `--output-format json` result; wrapped as `Program::Shell{"/bin/bash", "<script path>"}` with a `.bashrc` that echoes `noise` → returns the result text. Plus `oneshot_text_times_out_a_shell_program_and_its_agent`: script sleeps 30 s, timeout 1 s → None within 3 s.
- [ ] **Step 2:** `cargo test -p maya-core --lib launch::` → FAIL to compile.
- [ ] **Step 3:** Change the signatures and every caller.
- [ ] **Step 4:** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat: one-off runs start the brain's custom agent`.

### Task 5: The brain runs a `Program`

**Files:**
- Modify: `core/src/brain/driver.rs:29-38`, `core/src/brain/stdio.rs:178-191` and :248, `core/src/brain/opencode_drv.rs:854`, driver tests that set `l.binary` (`agy.rs:523`, `acp.rs:922`, `codex_drv.rs:1019`, `claude.rs:346,367,393`), `src-tauri/src/brain_app.rs:283-308`, `src-tauri/src/brain_route.rs:513`.

**Interfaces:**
- Consumes: `Program` (Task 2), `Config::brain_program` (Task 4).
- Produces:
  - `driver::Launch.program: Program` replaces `binary: PathBuf`.
  - `stdio::start_process` builds from `l.program.command()`; for a `Shell` program, `attach` drops stdout lines until the `START` line before feeding the protocol (the output clock still stamps them).
  - `opencode_drv` keeps `start_service` on a binary: `Program::Binary(p) => p`, a `Shell` → Err("OpenCode can't be a custom agent.") (unreachable through normalising, guarded anyway).
  - `brain_app::start_run` uses `config.brain_program()`.
  - `needs_restart` also returns true when `brain_custom()` changes (id or command).

- [ ] **Step 1: Write the failing tests:**
  - in `stdio.rs` tests (Unix-gated): `a_shell_programs_start_up_text_never_reaches_the_protocol`: a shell program whose `.bashrc` echoes `{"type":"bogus"}` then runs a fake agent printing one protocol line → the protocol sees only the agent's line.
  - in `brain_route.rs` tests: `a_new_custom_brain_agent_restarts_her`: same `agent`, `agent_custom` from None to `"agent-1"` (a ClaudeCode custom agent) → `needs_restart` true; changing an unrelated custom agent → false.
- [ ] **Step 2:** `cargo test --workspace brain` → FAIL.
- [ ] **Step 3:** Implement; update the driver tests to `l.program = Program::Binary(bin)`.
- [ ] **Step 4:** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat: Maya's brain can run on a custom agent`.

### Task 6: New sessions start custom agents, here and on other machines

**Files:**
- Modify: `core/src/launch.rs` (`LaunchOptions` :148, `session_command` :750), `core/src/actions.rs:745-810`, `core/src/reviews.rs:606` and `actions::launch_in_clone` (:1056; review and work-item starts follow the brain agent today, so they pass `config.brain_program()` and start the brain's custom agent when it has one), `core/src/net/protocol.rs` (caps; `Up::Board`), `core/src/net/routing.rs` (`AgentsReply`, `agents_reply`, new check), `src-tauri/src/lib.rs` (`list_agents` :1970, `start_session` :1990, `hello` caps), `core/src/net/merge.rs` (custom agents of a remote board).

**Interfaces:**
- Consumes: Tasks 1, 2.
- Produces:
  - `LaunchOptions.custom: Option<String>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`), the custom agent id.
  - `session_command(target, prompt_file, opts, session_id, program: &Program) -> String`: the program part comes from `program.shell_line(opts.agent)`; everything else unchanged.
  - In `actions::start_session`: with `options.custom = Some(id)`, the agent must exist in the config (`Err("That custom agent no longer exists on this machine.")`) and its kind must equal `options.agent`; models come from the kind (`agents::claude()` for Claude Code, else the kind's listed `AgentInfo` if installed, else an empty model list so only Default passes). The program is `program_for(kind, Some(agent))`. Without `custom`, today's path.
  - `protocol::CAP_CUSTOM_AGENTS = "custom-agents"`, sent in `hello` and `welcome.caps`.
  - `Up::Board.custom_agents: Option<Vec<CustomAgent>>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`); `merge::custom_agents_of(&boards, machine) -> Option<Vec<CustomAgent>>`.
  - `AgentsReply.custom: Vec<CustomAgent>` (`#[serde(default)]`); `agents_reply(…, custom: Vec<CustomAgent>)` fills it (local: the config's; remote: the board's, or empty).
  - `routing::check_remote_custom(custom: Option<&str>, remote: &Option<Vec<CustomAgent>>, machine: &str) -> Result<(), String>`: None → Ok; remote None → Err("\<machine\> runs an older Maya that cannot start custom agents."); id not listed → Err("That custom agent is not on \<machine\>.").

- [ ] **Step 1: Write the failing tests:**
  - `launch.rs`: `a_custom_agents_session_line_runs_through_the_shell`: `session_command` with `Program::Shell{"/bin/zsh","claude-max"}` contains `'/bin/zsh' -ic 'claude-max "$@"' maya-agent --model sonnet -- "$p"` for options `{agent: ClaudeCode, model: "sonnet"}`; `a_built_in_session_line_is_unchanged`: today's expected strings in the existing tests still pass with `Program::Binary`.
  - `actions.rs`: `a_start_with_a_custom_id_that_is_gone_is_refused` (exact message above); `a_start_whose_custom_kind_differs_is_refused`.
  - `routing.rs`: `check_remote_custom_refuses_an_older_maya_and_an_unknown_id` (both messages, with machine `"laptop"`); `agents_reply_carries_the_custom_agents`.
  - `protocol.rs`: `a_board_without_custom_agents_still_reads` (older JSON) and round-trip with them.
- [ ] **Step 2:** `cargo test --workspace` → the new tests FAIL.
- [ ] **Step 3:** Implement; `start_session` in `lib.rs` calls `check_remote_custom(options.custom.as_deref(), &merge::custom_agents_of(&boards, &machine), &machine)` after `check_remote_agent`.
- [ ] **Step 4:** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat: start a session with a custom agent, on any machine`.

### Task 7: Commands to save and delete a custom agent

**Files:**
- Modify: `src-tauri/src/lib.rs` (new commands, registered in the handler list).

**Interfaces:**
- Consumes: `custom_agent::{check_command, probe_config_dir, add, remove, SHELL_TIMEOUT}`, `program::user_shell` (Tasks 2–3); `update_config(app, f)` (lib.rs:2312).
- Produces (Tauri, async):
  - `save_custom_agent(command: String, kind: Harness) -> Result<SavedCustomAgent, String>`; `SavedCustomAgent { agent: CustomAgent, note: Option<String> }` camelCase. Steps: trim; `check_command`; for Claude Code, `probe_config_dir`; `add` through `update_config`. `note` is `Some("Sessions started with <command> won't show on the board yet.")` when the found folder is not `~/.claude` (compare by path components).
  - `delete_custom_agent(id: String) -> Result<(), String>` through `remove`.
- Logic lives in core (Tasks 1, 3); these commands only wire it, so their behaviour is tested there. Add one core test `the_note_is_given_only_for_another_config_folder` for a helper `custom_agent::board_note(command: &str, config_dir: Option<&str>, claude_dir: &Path) -> Option<String>` that the command uses.

- [ ] **Step 1:** Write `the_note_is_given_only_for_another_config_folder` (None for `None`, None for the claude dir itself with a trailing slash, the exact note for `~/.claude-max`).
- [ ] **Step 2:** `cargo test -p maya-core --lib custom_agent::` → FAIL.
- [ ] **Step 3:** Implement `board_note` and the two commands.
- [ ] **Step 4:** `cargo test --workspace` → PASS; `cargo build -p maya` → builds.
- [ ] **Step 5: Commit** `feat: save and delete custom agents from the app`.

### Task 8: The shared agent picker and the Custom form

**Files:**
- Create: `src/agent-picker.ts`, `src/agent-picker.test.ts`, `src/custom-agent-form.ts`, `src/custom-agent-form.test.ts`
- Modify: `src/types.ts` (`AgentsReply.custom?: CustomAgent[]`, `StartChoices.custom?: string`, `export interface SavedCustomAgent { agent: CustomAgent; note?: string }`)

**Interfaces:**
- Consumes: `harnessLabel` (`src/harness.ts`), `invoke`, the modal helpers in `src/modal.ts`, the pending helper (`src/pending.ts`).
- Produces:
  - `export const NEW_CUSTOM = "new-custom";`
  - `export const CUSTOM_KINDS: Harness[] = ["claude-code","codex","grok","kiro","antigravity"];`
  - `export function agentValue(agent: Harness, custom?: string): string` → `"claude-code"` or `"custom:agent-3"`.
  - `export function parseAgentValue(v: string, custom: CustomAgent[]): { agent: Harness; custom?: string } | "new"`: `NEW_CUSTOM` → `"new"`; `"custom:<id>"` → that agent's kind and id (an unknown id → `{ agent: "claude-code" }`); anything else → `{ agent: v }`.
  - `export function customLabel(c: CustomAgent): string` → `"claude-max · Claude Code"`.
  - `export function agentOptions(builtins: AgentInfo[], custom: CustomAgent[], allowNew: boolean): { value: string; label: string }[]`: built-ins in their order, then custom agents, then `{NEW_CUSTOM, "Custom…"}` when `allowNew`.
  - `export function fillAgentSelect(select: HTMLSelectElement, options: { value: string; label: string }[], selected: string): void`, built with `keepEqualChildren` so an unchanged list is not repainted.
  - `export function openCustomAgentForm(): Promise<SavedCustomAgent | null>`: a modal with a command text field (placeholder `claude-max`), a kind `<select>` of `CUSTOM_KINDS` labels, Save and Cancel. Save calls `invoke("save_custom_agent", { command, kind })` under the pending spinner `custom-agent-save`; an error shows inline in the form; success resolves with the result.

- [ ] **Step 1: Write the failing tests:**
  - `agent-picker.test.ts`: `lists built-ins, then custom agents, then Custom…`; `leaves Custom… out when new agents are not allowed`; `round-trips a custom value to its kind` (`parseAgentValue("custom:agent-3", [{id:"agent-3",command:"claude-max",kind:"claude-code"}])` → `{agent:"claude-code", custom:"agent-3"}`); `a value for an unknown custom id parses as the built-in default` → `{agent:"claude-code"}`; `fillAgentSelect keeps the same option nodes when nothing changed`.
  - `custom-agent-form.test.ts`: `saves the trimmed command and kind` (mock `invoke` called with `{command:"claude-max", kind:"claude-code"}`); `shows the backend's error and stays open`; `Cancel resolves null`; `offers no OpenCode kind`.
- [ ] **Step 2:** `pnpm test -- agent-picker custom-agent-form` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `pnpm test -- agent-picker custom-agent-form` → PASS.
- [ ] **Step 5: Commit** `feat: one agent picker with a Custom choice`.

### Task 9: Use the picker in New session, Settings and first run

**Files:**
- Modify: `src/newsession.ts` (:315-331 the agent select, :55-61 `optionFields`, :741-765 listing, :803-806 start), `src/settings.ts` (:1235-1275 brain agent and model, :2759-2760 save; a new "Custom agents" list near the brain agent), `src/firstrun.ts` (:57-79, :133-134)
- Test: `src/newsession.test.ts`, `src/newsession-flow.test.ts`, `src/settings*.test.ts`, `src/firstrun.test.ts`, `src/mobile/*` where the form is shared.

**Interfaces:**
- Consumes: Task 8's functions; `list_agents` now returning `custom`; `save_custom_agent`, `delete_custom_agent`.
- Behaviour to build:
  - **New session**: the agent select uses `agentOptions(reply.agents, reply.custom ?? [], allowNew)`, where `allowNew` is true only for this machine and never on the phone. The select now shows whenever there is more than one option, Custom… counting. Picking Custom… opens the form; on save, re-list and select the new agent; on cancel, go back to the previous choice. The model, effort and mode fields follow the agent's kind. `StartChoices.custom` is sent for a custom pick. When the picked custom agent's `configDir` is set and isn't `~/.claude`, the form shows the note `Sessions started with <command> won't show on the board yet.` under the picker.
  - **Settings → brain**: the same select (allowNew true). Saving writes `agent` (the kind) and `agentCustom` (the id, or removes it for a built-in) in one `saveConfig`.
  - **Settings → Custom agents**: a list of this machine's custom agents, each row with `label` and a Delete button (`data-pending="custom-agent-delete:<id>"`) calling `delete_custom_agent`, whose error shows on the row. Plus "+ Add a custom agent", which opens the form. Repaint with `morph`.
  - **First run**: after the built-in radios, a "Custom…" radio that opens the form. A saved agent becomes the brain (`agent` = kind, `agentCustom` = id).

- [ ] **Step 1: Write the failing tests:**
  - `newsession`: `the agent select lists custom agents and Custom… on this machine`; `the phone's form offers no Custom…`; `a custom pick sends its id and kind`; `the board note shows for a custom Claude agent with its own config folder`; `cancelling the Custom form goes back to the previous agent`.
  - `settings`: `saving a custom brain agent writes agent and agentCustom together`; `picking a built-in brain agent clears agentCustom`; `Delete shows the backend's refusal on the row`.
  - `firstrun`: `Custom… saves the new agent as the brain`.
- [ ] **Step 2:** `pnpm test` → the new tests FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `pnpm test` → PASS; `pnpm build` → no type errors.
- [ ] **Step 5: Commit** `feat: pick custom agents in New session, Settings and first run`.

### Task 10: Release

**Files:** `RELEASE_NOTES.md`, the version files via `scripts/set-version.sh`.

- [ ] **Step 1:** `git fetch origin main && git show origin/main:package.json | grep '"version"'` → note `main`'s version; the new one is the next minor (from 0.71.0 → `0.72.0`).
- [ ] **Step 2:** `sh scripts/set-version.sh 0.72.0`; `git diff --stat` shows `Cargo.lock` changed too (see memory: it sometimes doesn't; if not, run `cargo update -p maya --offline` or rebuild).
- [ ] **Step 3:** Add at the top of `RELEASE_NOTES.md`:
  ```
  # 0.72.0

  ## New

  - Wherever you pick an agent (New session, Settings, first run), you can now add your own: type the shell command you use, such as an alias like `claude-max`, and say what kind of agent it is. Maya starts it through your shell, so your aliases work.
  - Maya's brain can run on one of your own agents too.
  - Sessions started with a Claude agent that uses its own config folder don't show on the board yet; Maya tells you when you pick one.
  ```
- [ ] **Step 4:** `pnpm test && cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `chore(release): 0.72.0` (version files + release notes together).
