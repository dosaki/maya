# Routines between machines and on the phone (PR 3b) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every Maya and the phone see every machine's routines, runs and questions, and can Run now, Pause, Resume, Stop, answer and read history and logs on any of them. A routine's banners reach every Maya and the phone, and only the main speaks them.

**Architecture:**
- Each machine sends its own routines to the main as one `MachineRoutines`, in `Up::Routines` (assistant → main).
- The main keeps each machine's copy beside its board (`RemoteBoard.routines`). It merges them with its own into a `RoutinesSnapshot` and sends `Down::Routines` to every Maya and phone with `CAP_ROUTINES`, the way `Down::Work` travels.
- A request on another machine's routine (`RoutineOp`) goes to the main as `Request::Routine`. The main runs it itself, or forwards it to the owner as `CommandKind::Routine`.
- Banners travel as recent `alerts` in each machine's copy. Each receiver posts the ones it hasn't seen yet.

**Tech Stack:** Rust (maya-core `core/`, the app `src-tauri/`, the phone `mobile/`), TypeScript (vitest/jsdom) in `src/`.

**Spec:** `docs/superpowers/specs/2026-12-16-routines-design.md`. §7 is this PR; §2, §4 and §8 cover the parts that cross machines. "PR 3a" in §3 records what shipped in 0.75.0.

## Global Constraints

- **Release:** version 0.76.0 (a `feat` on 0.75.0). Bump with `sh scripts/set-version.sh 0.76.0`, check that `Cargo.lock` changed, and add a `# 0.76.0` section to `RELEASE_NOTES.md`. Both go in one `chore(release): 0.76.0` commit (Task 8).
- **Formatting:** never run `cargo fmt`. Match the style around each edit (long lines are normal here).
- **Platform-only tests:** gate Unix-only tests with `#[cfg(unix)]`.
- **Repaints:** use `morph` (`src/morph.ts`), never `replaceChildren`. A `data-pending` name carries the row's key, and here that key includes the machine: `routine-run:<machine>/<id>`. Routine ids (`routine-N`) and question ids repeat across machines.
- **Locks:** never hold a lock across slow work (a request, a file read, a network send), and never hold two locks at once.
- **Older peers:** each new field is `#[serde(default, skip_serializing_if = …)]`. An older main ignores `Up::Routines`. An older assistant is never sent `CommandKind::Routine`: the main refuses with "\<machine\>'s Maya is too old for routines." when that machine's `RemoteBoard.routines` is `None`.
- **Wording:** say "this machine", not "this Mac". Anything a run or a user wrote is set as text only, never as HTML.
- **Away:** an away machine's section is greyed, headed "\<machine\> is away", and its buttons are disabled.
- **Phone:** the phone shows the list, Waiting for you, Run now, Pause/Resume, Stop, History, logs and answering. It cannot create, edit or delete.
- **Speaking:** only the main speaks a routine's banner (`reminder_rules`). Other Mayas show the banner only. The phone posts a notification and never speaks it.

## Rulings made while planning (the user can overturn any)

- **Requests skip the mirror gate.** `Request::Routine` is answered before the mirror gate, as `Request::Action` is: a desktop assistant does not mirror, yet §2 says every Maya can Run now, Pause, Stop and answer. Group membership is the trust line. Cost if wrong: an unmirrored member could start or answer another machine's routine. To undo, move the match arm below the gate.
- **No forwarded Create or Edit.** Creating and editing are not forwarded in this PR. §2 and §8 put them on the owning machine. The brain's forwarded Create is PR 4's, and the brain can read the agents from the boards' `custom_agents`. The form's "machine field" is therefore a read-only line, "Runs on \<this machine's name\>".
- **History stays at home.** A machine's copy carries each routine's last run and its live run, not its history. History and logs are fetched on demand (`RoutineOp::History`, `RoutineOp::Log`).
- **Losing the main clears other machines.** When an assistant loses its main, it shows only its own routines. Without the main it has no fresh view of the others.
- **Alerts on first sight.** On first sight of a machine (since this Maya or phone started), its alerts older than 2 minutes are marked seen without a banner. A Maya that restarts therefore doesn't replay old banners.

## Review Focus

1. **Same id on two machines.** A routine (or question) with the same id on two machines: a Run now, an open History or a spinner on one must not touch the other. Pin with the Task 6 test `same_ids_on_two_machines_stay_apart`.
2. **Snapshots echoing back.** An assistant must never be sent its own entry back, which would show its routines twice. Pin with the Task 2 test `a_peer_is_not_sent_its_own_routines`.
3. **An away machine.** Its buttons are disabled, and a request that races in is refused with "\<machine\> is away." rather than waiting out a timeout. Pin with the Task 4 test `a_request_for_an_away_machine_is_refused_at_once` and the Task 6 test `an_away_machine_is_greyed_and_its_buttons_disabled`.
4. **Double banners.** The main must not banner its own alert twice (local and via the merge), and an alert must not repeat when the snapshot is re-sent. Pin with the Task 1 test `fresh_alerts_post_once_and_skip_old_ones_on_first_sight` and the Task 5 note on the main's own entry.
5. **An older peer.** An older main gets `Up::Routines` and ignores it. An older assistant must not be sent `CommandKind::Routine`. Pin with the Task 4 test `an_older_assistant_is_refused_without_sending`.

---

### Task 1: The wire types and the merge (core)

**Files:**
- Create: `core/src/routine/view.rs`
- Modify: `core/src/routine/mod.rs` (add `pub mod view;`), `core/src/net/protocol.rs`, `src-tauri/src/routines_app.rs` (use the moved types)
- Test: in `core/src/routine/view.rs` and `core/src/net/protocol.rs`

**Interfaces:**
- Produces (`maya_core::routine::view`):
  - `RoutineRow` and `LiveRun`, moved unchanged from `src-tauri/src/routines_app.rs`. They now derive `Serialize, Deserialize, Clone, Debug, PartialEq` with `rename_all = "camelCase"`, and `routines_app` `use`s them.
  - `RoutineAlert { id: String, at: u64, title: String, body: String, speak: Option<String> }` (camelCase; `speak` is skipped when None).
  - `MachineRoutines { machine: String, away: bool, routines: Vec<RoutineRow>, waiting: Vec<Question>, scheduler: bool, alerts: Vec<RoutineAlert> }`. Every field except `machine` is `#[serde(default)]`; `away` and `alerts` are skipped when false or empty.
  - `RoutinesSnapshot { machines: Vec<MachineRoutines> }`, which derives `Default`.
  - `RoutineOp`, `#[serde(tag = "op", rename_all = "camelCase")]`, with variants `RunNow { id }`, `SetEnabled { id, enabled: bool }`, `Stop { id }`, `Answer { id, answer }`, `Dismiss { id }`, `History { id }` and `Log { id, run }`. All ids are `String`.
  - `pub const ALERTS_KEPT: usize = 20; pub const ALERT_FRESH_MS: u64 = 10 * 60_000; pub const FIRST_SIGHT_MS: u64 = 2 * 60_000;`
  - `pub fn merged(own: Option<MachineRoutines>, remotes: impl IntoIterator<Item = MachineRoutines>) -> RoutinesSnapshot`: own first, then the rest sorted by `machine`.
  - `pub fn for_peer(snap: &RoutinesSnapshot, peer: &str) -> RoutinesSnapshot`: the snapshot without the entry whose `machine == peer`.
  - `#[derive(Default)] pub struct SeenAlerts`, with `pub fn fresh(&mut self, machines: &[MachineRoutines], now: u64) -> Vec<(String, RoutineAlert)>`: the `(machine, alert)` pairs not seen yet. On first sight of a machine, alerts older than `FIRST_SIGHT_MS` are marked seen without being returned. Seen ids no longer in a machine's list are forgotten, so memory stays bounded.
- Produces (`maya_core::net::protocol`):
  - `pub const CAP_ROUTINES: &str = "routines";`. Its doc says: from an assistant or a phone in `hello`, it wants `Down::Routines` and takes `CommandKind::Routine`; from a main in `welcome.caps`, it reads `Up::Routines` and answers `Request::Routine`.
  - `Up::Routines(MachineRoutines)`, `Down::Routines(RoutinesSnapshot)`, `Request::Routine(RoutineOp)` and `CommandKind::Routine { op: RoutineOp }`.

- [ ] **Step 1: Write the failing tests** in `view.rs`:

```rust
#[test]
fn merged_puts_own_first_then_by_name_and_for_peer_drops_its_entry() {
    let m = |n: &str| MachineRoutines { machine: n.into(), ..Default::default() };
    let s = merged(Some(m("Mac")), [m("zed"), m("laptop")]);
    assert_eq!(s.machines.iter().map(|x| x.machine.as_str()).collect::<Vec<_>>(), ["Mac", "laptop", "zed"]);
    assert_eq!(for_peer(&s, "laptop").machines.iter().map(|x| x.machine.as_str()).collect::<Vec<_>>(), ["Mac", "zed"]);
}

#[test]
fn fresh_alerts_post_once_and_skip_old_ones_on_first_sight() {
    let a = |id: &str, at: u64| RoutineAlert { id: id.into(), at, title: "t".into(), body: "b".into(), speak: None };
    let now = 1_000_000_000;
    let mut seen = SeenAlerts::default();
    let one = MachineRoutines { machine: "laptop".into(), alerts: vec![a("old", now - FIRST_SIGHT_MS - 1), a("new", now - 1000)], ..Default::default() };
    assert_eq!(seen.fresh(std::slice::from_ref(&one), now).iter().map(|(_, x)| x.id.as_str()).collect::<Vec<_>>(), ["new"]);
    assert!(seen.fresh(std::slice::from_ref(&one), now).is_empty(), "a re-sent snapshot posts nothing");
    let two = MachineRoutines { alerts: vec![a("new", now - 1000), a("later", now - FIRST_SIGHT_MS - 5)], ..one.clone() };
    assert_eq!(seen.fresh(&[two], now).iter().map(|(m, x)| (m.as_str(), x.id.as_str())).collect::<Vec<_>>(), [("laptop", "later")], "after first sight, any new id posts");
}
```

Add `MachineRoutines: Default` so the tests build.

In `protocol.rs`, add `routines_messages_round_trip`. It encodes and decodes each of `Up::Routines`, `Down::Routines`, `Request::Routine(RoutineOp::Answer{..})` and `Down::Command { id: 1, kind: CommandKind::Routine { op: RoutineOp::Log{..} } }`, and asserts that each comes back equal. It also asserts that `serde_json::to_value(RoutineOp::SetEnabled { id: "routine-1".into(), enabled: false })` is `{"op":"setEnabled","id":"routine-1","enabled":false}`.

- [ ] **Step 2: Run them and check that they fail.**
  Run: `cargo test -p maya-core routine::view net::protocol::tests::routines_messages_round_trip`
  Expected: the build fails, because the types don't exist yet.

- [ ] **Step 3: Implement the types, `merged`, `for_peer` and `SeenAlerts`.**
  Move `RoutineRow` and `LiveRun` from `routines_app.rs`, and import them back there. Add the four protocol variants and the cap. `SeenAlerts` holds a `HashMap<String, HashSet<String>>` keyed by machine.

- [ ] **Step 4: Run the tests and check that they pass.**
  Run: `cargo test -p maya-core routine:: net::protocol && cargo build -p maya`
  Expected: PASS. The app still builds with the moved types.

- [ ] **Step 5: Commit.**
  `git commit -m "feat: routines wire types: a machine's routines, the merged snapshot, routine requests"`

---

### Task 2: The main's server keeps each machine's routines and sends the snapshot

**Files:**
- Modify: `core/src/net/server.rs`, `core/src/net/merge.rs`
- Test: `core/src/net/server.rs` (the tests module, next to the `Down::Work` tests near line 5980)

**Interfaces:**
- Consumes: the Task 1 types and `CAP_ROUTINES`.
- Produces:
  - `RemoteBoard.routines: Option<MachineRoutines>`: the machine's last `Up::Routines`, with `machine` set to the main's label for it and `away = !connected`. `None` until it sends one, and always from an older Maya.
  - `merge::routines_of(remotes: &[RemoteBoard]) -> Vec<MachineRoutines>`: every remote's copy.
  - `merge::takes_routines(remotes: &[RemoteBoard], machine: &str) -> bool`: true when that machine's `routines` is `Some`.
  - `Notify::routines_changed(&self) {}`, a default no-op, called after an `Up::Routines` is stored.
  - `ServerHandle::routines(&self, snap: RoutinesSnapshot)`: works like `ServerHandle::work`. Each connected peer with `CAP_ROUTINES` gets `Down::Routines(for_peer(&snap, <its label>))` unless that exact encoding went last (`Conn.routines_sent: Option<Arc<str>>`). The snapshot is kept, and a peer that connects later gets its own filtered copy right after `welcome` (and after `Down::Work`, when it gets that too).
  - In the link handler, `Up::Request { id, machine, request: request @ Request::Routine(_) }` is answered before the mirror gate, next to the `Request::Action` arm. It goes through `answer_off_thread` with `machine` cleaned as the gated arm cleans it (the main's own name, like none, means `None`).
  - `Peer.routines: Option<MachineRoutines>` is stored on `Up::Routines` for the current connection only (the same `serial` check as `Up::Commands`), followed by `sync_boards()` and `notify.routines_changed()`.

- [ ] **Step 1: Write the failing tests.**
  - `an_assistants_routines_reach_the_boards_and_tell_the_app`: a paired peer sends `Up::Routines(MachineRoutines { machine: "ignored".into(), .. })`. Then `remote_boards()` lists `routines: Some(..)` with `machine == <its label>`, and the test `Notify` counted one `routines_changed`.
  - `a_peer_is_not_sent_its_own_routines`: pair "laptop" and "Pixel" with `[CAP_ROUTINES]`, then call `handle.routines(snapshot of "Mac", "laptop", "Pixel")`. "laptop" receives the machines `["Mac", "Pixel"]`, and the same snapshot sent again yields no second frame (`until_pong`).
  - `the_stored_routines_follow_welcome`: a peer with `CAP_ROUTINES` that connects after `routines(..)` receives `Down::Routines` right after `welcome`; a peer without the cap never does.
  - `a_routine_request_is_answered_without_mirroring`: a peer without `CAP_MIRROR` sends `Request::Routine(RoutineOp::RunNow{..})` with `machine: Some("laptop")`. The test `Notify::request` sees `(Some("laptop"), Request::Routine(..))`. The same peer's `Request::ListDirs` is still refused by the gate.

- [ ] **Step 2: Run them and check that they fail.**
  Run: `cargo test -p maya-core net::server::tests::an_assistants_routines net::server::tests::a_peer_is_not_sent net::server::tests::the_stored_routines net::server::tests::a_routine_request`
  Expected: FAIL.

- [ ] **Step 3: Implement it** as the Interfaces say. In `sync_boards`, `routines` comes from the peer, relabelled and with `away` set from the board's `connected`.

- [ ] **Step 4: Run the tests and check that they pass.**
  Run: `cargo test -p maya-core net::`
  Expected: PASS, and the older `net::` tests still pass.

- [ ] **Step 5: Commit.**
  `git commit -m "feat: the main keeps each machine's routines and sends every Maya the rest"`

---

### Task 3: The assistant's client sends its routines and takes the snapshot

**Files:**
- Modify: `core/src/net/client.rs`
- Test: `core/src/net/client.rs` (the tests module, next to the `Up::Commands` and `Worker` tests)

**Interfaces:**
- Consumes: the Task 1 types.
- Produces:
  - `Executor::routines(&self) -> Option<MachineRoutines> { None }`: this machine's routines, or `None` from a Maya without them.
  - `ClientNotify::routines(&self, _snap: RoutinesSnapshot) {}`: the main's `Down::Routines`. It runs on the client thread, so it must not wait.
  - In the board turn, when the main's `welcome.caps` held `CAP_ROUTINES` (keep that as a bool beside `reads_terminals`), and `exec.routines()` is `Some` and differs from what this connection last sent, send `Up::Routines(..)`. The first board turn of a connection always sends it.
  - `Down::Routines(snap)` calls `notify.routines(snap)`.

- [ ] **Step 1: Write the failing tests.**
  - `routines_go_up_to_a_main_that_reads_them_and_only_when_changed`. Against a fake main whose welcome lists `CAP_ROUTINES`, the first `Up::Routines` arrives within 10 s. Changing the executor's value and setting `board_requested` sends one more. An unchanged value sends none within a 2 s window, using a helper like `commands_within`.
  - `a_main_without_the_cap_is_sent_no_routines`: a fake main with no caps receives no `Up::Routines` in a 2 s window.
  - `down_routines_reaches_the_app`: `handle_for_test(Down::Routines(snap.clone()), ..)` hands `snap` to `ClientNotify::routines`, mirroring the `Worker` test at line 1483.

- [ ] **Step 2: Run them and check that they fail.**
  Run: `cargo test -p maya-core net::client::tests::routines_go_up net::client::tests::a_main_without_the_cap net::client::tests::down_routines`
  Expected: FAIL.

- [ ] **Step 3: Implement it** as the Interfaces say.

- [ ] **Step 4: Run the tests and check that they pass.**
  Run: `cargo test -p maya-core net::client`
  Expected: PASS.

- [ ] **Step 5: Commit.**
  `git commit -m "feat: an assistant sends its routines to the main and takes the others back"`

---

### Task 4: Routine requests on any machine, through the main (app)

**Files:**
- Modify: `src-tauri/src/routines_app.rs`, `src-tauri/src/net_app.rs`, `src-tauri/src/lib.rs` (the main's `Notify` caps, the invoke handler)
- Test: `src-tauri/src/routines_app.rs` (tests module)

**Interfaces:**
- Consumes: Task 1's `RoutineOp`; Task 2's `merge::takes_routines` and `merge::is_connected`; `net_app::send_command`; `state.lane.request`; `ROUTE_TIMEOUT`.
- Produces:
  - `routines_app::serve(app: &AppHandle, op: RoutineOp) -> Result<Option<Value>, String>`. It runs `op` on this machine, through the same code the existing commands use. Refactor each `#[tauri::command]` to a plain `fn` that both call. The data returned: `History` gives the runs as JSON, `Log` the text, `SetEnabled` the saved routine, and the rest `None`.
  - `routines_app::route(app: &AppHandle, machine: Option<&str>, op: RoutineOp) -> Result<Option<Value>, String>`, on a main:
    - `None` serves the op here.
    - `Some(m)` refuses with `"{m} is away."` unless `merge::is_connected`.
    - It refuses with `"{m}'s Maya is too old for routines."` unless `merge::takes_routines`.
    - Otherwise it calls `send_command(app, m, CommandKind::Routine { op }, ROUTE_TIMEOUT)`.
    - The check itself is a pure `fn route_check(remotes: &[RemoteBoard], machine: &str) -> Result<(), String>`, so it can be tested.
  - Wiring:
    - `serve_request` gains the arm `Request::Routine(op) => crate::routines_app::route(app, machine, op)`.
    - `execute` gains the arm `CommandKind::Routine { op } => crate::routines_app::serve(app, op)`.
    - `caps_list()` gains `CAP_ROUTINES`.
    - The main's `main_caps` pushes `CAP_ROUTINES`.
  - `#[tauri::command(async)] routine_on(app, machine: String, op: RoutineOp) -> Result<Option<Value>, String>`, which the page uses for another machine's routine:
    - On an assistant, `state.lane.request(Some(machine), Request::Routine(op), ROUTE_TIMEOUT)`, with `NOT_CONNECTED` turned into "Maya is not connected to the main."
    - Otherwise, `route(app, Some(&machine), op)`.
  - Register `routine_on` in `lib.rs`'s `generate_handler!`.

- [ ] **Step 1: Write the failing tests** for `route_check`, with `RemoteBoard` fixtures:
  - `a_request_for_an_away_machine_is_refused_at_once`: `connected: false` returns `Err("laptop is away.")`.
  - `an_older_assistant_is_refused_without_sending`: connected with `routines: None` returns `Err("laptop's Maya is too old for routines.")`.
  - An unknown machine returns `Err("laptop is away.")`.
  - Connected with `routines: Some(..)` returns `Ok(())`.
  - Also add `an_assistant_offers_routines` to `net_app.rs`'s tests: `caps_list()` contains `CAP_ROUTINES`.

- [ ] **Step 2: Run them and check that they fail.**
  Run: `cargo test -p maya routines_app::tests::a_request_for net_app::tests::an_assistant_offers_routines`
  Expected: FAIL.

- [ ] **Step 3: Implement it** as the Interfaces say. The existing commands keep their names and behaviour.

- [ ] **Step 4: Run the tests and check that they pass.**
  Run: `cargo test -p maya routines_app net_app`
  Expected: PASS.

- [ ] **Step 5: Commit.**
  `git commit -m "feat: run, pause, stop and answer another machine's routine through the main"`

---

### Task 5: The snapshot flows, other machines reach the page, and banners travel (app)

**Files:**
- Modify: `src-tauri/src/routines_app.rs`, `src-tauri/src/net_app.rs` (`TauriExecutor::routines`, `TauriClientNotify::routines`, `disconnected`), `src-tauri/src/lib.rs` (`TauriNetNotify::routines_changed` and `board_changed`)
- Test: `src-tauri/src/routines_app.rs`

**Interfaces:**
- Consumes: Tasks 1–4; `work_app::this_name(&state)` (make it `pub(crate)` if it isn't); `crate::remote_boards(&state)`; `net_app::push_board(app)`; `reminder_rules(app)`.
- Produces:
  - **Alerts.** `RoutineService.alerts: VecDeque<RoutineAlert>`, holding at most `ALERTS_KEPT`. Every banner the service decides on is also pushed there: each `Effect::Banner` from `note`, and the three-failures body from `finished` and `begin`'s `Failed`. Ids are `"<startup ms>-<n>"`, `at` is now, and `speak` is the effect's.
  - **This machine's copy.** `RoutineService::machine_routines(&self, now: u64, hook: bool, name: &str) -> MachineRoutines`: the view's rows, waiting and scheduler, plus the alerts younger than `ALERT_FRESH_MS`.
  - **The page's view.** `RoutinesView` gains `machine: String` (this machine's network name, from `this_name`) and `others: Vec<MachineRoutines>` (camelCase, `others` defaulting to empty).
  - **`RoutinesNet`**, a new state type behind its own `Mutex` in `AppState`, field `routines_net`:
    - `own: Option<MachineRoutines>`: the copy `emit` last built;
    - `others: Vec<MachineRoutines>`: on a main, from the remote boards; on an assistant, the main's last snapshot;
    - `seen: SeenAlerts`.
  - **`emit(app)`** builds the view and this machine's copy, stores the copy in `routines_net.own`, fills `view.others` from `routines_net.others`, and emits `"routines"`. Then:
    - on an assistant, it calls `net_app::push_board(app)`;
    - otherwise, it calls `share(app)`.
  - **`share(app)`**, on a main: `others = merge::routines_of(&remote_boards)`, and `server.routines(merged(own, others))` when a server runs. It takes each lock alone, and sends with none held.
  - **`network_changed(app)`**, on a main:
    - It recomputes `others` from the remote boards.
    - When they differ from the stored ones, it stores them, emits `"routines"` and calls `share`.
    - It runs `seen.fresh(&others, now)` and shows each alert: the banner titled `"{title} ({machine})"`, with `BannerClick::Routines`, under `reminder_rules`. That speaks only on the main, and only the alert's `speak` line.
    - It is called from `TauriNetNotify::routines_changed` and from `board_changed`, which is how a link that went down turns a machine away.
  - **`from_main(app, snap)`**, on an assistant, from `TauriClientNotify::routines`: it stores `snap.machines` as `others`, emits, and shows the fresh alerts as above (`reminder_rules` gives an assistant no voice). `TauriClientNotify::disconnected` clears `others` and emits.
  - **`TauriExecutor::routines()`** returns `routines_net.own` when set. Otherwise it builds the copy once (`machine_routines`).
  - The routines thread calls `emit` once when it starts, so `own` is set early.
  - The main's own alerts are banned locally by `show`/`failing`, as in 3a. They are never in `others`, because a main's `others` only holds remote boards. Keep it that way.

- [ ] **Step 1: Write the failing tests** on `RoutineService`:
  - `a_runs_banners_and_the_failure_banner_become_alerts`: an `AskUser` note and a third failure each leave one alert, with the effect's title, body and speak.
  - `the_alerts_keep_twenty_and_the_copy_drops_old_ones`: 25 alerts leave 20. `machine_routines(now, ..)` leaves out an alert from `now - ALERT_FRESH_MS - 1` and names the machine as given.

- [ ] **Step 2: Run them and check that they fail.**
  Run: `cargo test -p maya routines_app::tests::a_runs_banners routines_app::tests::the_alerts_keep`
  Expected: FAIL.

- [ ] **Step 3: Implement it** as the Interfaces say.

- [ ] **Step 4: Run the tests and check that they pass.**
  Run: `cargo test -p maya`
  Expected: PASS. Every existing `routines_app` test still passes with the new `RoutinesView` fields.

- [ ] **Step 5: Commit.**
  `git commit -m "feat: every Maya sees every machine's routines, and their banners reach every Maya"`

---

### Task 6: The Routines tab shows every machine (desktop page)

**Files:**
- Modify: `src/types.ts`, `src/routines.ts`, `src/routine-form.ts`, `src/main.ts`, `src/styles.css`
- Test: `src/routines.test.ts`, `src/routine-form.test.ts`

**Interfaces:**
- Consumes: the `"routines"` event, now carrying `machine` and `others`, and `routine_on({ machine, op })`, where `op` is `{ op: "runNow" | "setEnabled" | "stop" | "answer" | "dismiss" | "history" | "log", id, enabled?, answer?, run? }`.
- Produces:
  - **Types.** `MachineRoutines { machine; away?; routines: RoutineRow[]; waiting: RoutineQuestion[]; scheduler: boolean; alerts? }` and `RoutineOp`, both in `types.ts`. `RoutinesView` gains `machine?: string`, `others?: MachineRoutines[]` and `phone?: boolean`. With `phone`, the page has no section of its own and no New routine.
  - **`waitingCount(view)`** counts this machine's questions plus every other machine's.
  - **`anyRunning(view)`** is true for a running row on any machine that is not away.
  - **The paint:**
    - Waiting for you lists every machine's questions. A question from another machine is headed "\<routine\> · \<machine\>".
    - Then "This machine", unless `phone`.
    - Then one section per other machine, headed with its name. An away machine's section has the class `routines__away`, the line "\<machine\> is away", and every button `disabled`.
    - Other machines' rows offer Run now, Pause/Resume, Stop and History, never Edit or Delete.
  - **Keys:**
    - Every `data-` row key and `data-pending` name carries the machine: `""` for this machine, else its name. The pending names are `routine-run:<machine>/<id>` (likewise `routine-stop`, `routine-pause`, `routine-answer`, `routine-dismiss`).
    - The page's `open` and `logs` maps are keyed `<machine>/<id>` and `<machine>/<id>/<run>`.
  - **Commands:** an act on another machine's row or question calls `invoke("routine_on", { machine, op })`. This machine's acts keep today's commands.
  - **The form's machine line.** `openRoutineForm` takes `machine: string` in its deps and shows the read-only line "Runs on \<machine\>" (or "Runs on this machine" when the name is empty) above the agent field.

- [ ] **Step 1: Write the failing tests** in `routines.test.ts`. Each paints with a fixture `RoutinesView` holding `others`:
  - `same_ids_on_two_machines_stay_apart`: this machine and "laptop" both have `routine-1`. Clicking laptop's Run now calls `invoke("routine_on", { machine: "laptop", op: { op: "runNow", id: "routine-1" } })`, and its button carries `data-pending="routine-run:laptop/routine-1"`. Opening laptop's History calls `routine_on` with `{ op: "history", id: "routine-1" }` and leaves this machine's row closed.
  - `an_away_machine_is_greyed_and_its_buttons_disabled`: an away "laptop" section has the class `routines__away`, contains "laptop is away", and every button in it is `disabled`. A click calls nothing.
  - `other_machines_offer_no_edit_and_their_questions_answer_through_routine_on`: laptop's row has no `[data-act=edit]`. Answering laptop's question with an option calls `routine_on` with `{ op: "answer", id: <q>, answer: <option> }`. The Waiting for you heading counts both machines' questions, and so does `waitingCount`.
  - `a_phone_view_has_no_section_of_its_own_and_no_new_routine`: with `phone: true`, the tab has no "This machine" section and no `[data-act=new]`.

  In `routine-form.test.ts`, add `the_form_says_which_machine_runs_the_routine`: deps with `machine: "Mac"` show "Runs on Mac".

- [ ] **Step 2: Run them and check that they fail.**
  Run: `pnpm vitest run src/routines.test.ts src/routine-form.test.ts`
  Expected: FAIL.

- [ ] **Step 3: Implement it.** `src/main.ts` passes `machine: routines?.machine ?? ""` to the form.

- [ ] **Step 4: Run the tests and check that they pass.**
  Run: `pnpm vitest run && pnpm tsc --noEmit`
  Expected: PASS.

- [ ] **Step 5: Commit.**
  `git commit -m "feat: the Routines tab lists every machine's routines, away ones greyed"`

---

### Task 7: Routines on the phone

**Files:**
- Modify: `mobile/src/hub.rs` (caps, the held snapshot, alerts), `mobile/src/alerts.rs` (`routine_post`), `mobile/src/commands.rs` and `mobile/src/lib.rs` (commands, the sink), `mobile/web/index.html` (tab and pane), `src/mobile/main.ts` (the tab), `src/mobile/notify-tap.ts` or `src/mobile/mywork-tab.ts` (where `MY_WORK_TAP` is opened)
- Test: `mobile/src/hub.rs` and `mobile/src/alerts.rs` tests; `src/mobile/routines-phone.test.ts` (new)

**Interfaces:**
- Consumes: Task 1's types and `CAP_ROUTINES`; Task 6's `renderRoutines` with `phone: true`.
- Produces:
  - **Caps.** `phone_caps()` adds `CAP_ROUTINES`.
  - **`Hub`**, field `routines: Mutex<RoutinesHeld>`, taken alone. `RoutinesHeld` holds `snapshot: RoutinesSnapshot` and `seen: SeenAlerts`.
    - `pub fn routines_view(&self) -> serde_json::Value` returns `{ routines: [], waiting: [], scheduler: true, phone: true, others: <snapshot.machines> }`, the desktop page's shape.
    - `pub(crate) fn take_routines(&self, snap)` keeps the snapshot, posts `alerts::routine_post` for each fresh alert, and calls `sink.routines(&view)`.
    - Leaving or losing the main clears the snapshot (where `forget_work` runs) and tells the page.
  - **`Sink::routines(&self, _view: &Value) {}`.** `lib.rs` emits it as `"routines"`.
  - **`ClientNotify::routines`** for the hub's notify calls `take_routines`, guarded by `stop` like `work`.
  - **Commands:**
    - `routines_state(hub) -> Value` returns the view.
    - `routine_on(hub, machine: String, op: RoutineOp) -> Result<Option<Value>, String>` returns `hub.request(Some(&machine), Request::Routine(op))`.
    - Both are registered in `generate_handler!`.
  - **`alerts::ROUTINES_TAP: &str = "maya:routines"`.**
  - **`alerts::routine_post(machine: &str, a: &RoutineAlert) -> Post`:**
    - id `-notification_id(&format!("routine:{machine}/{}", a.id))`;
    - `Kind::Decision`, titled `"{title} ({machine})"`;
    - body and long body from `a.body` (long body truncated to `LONG_BODY_CHARS`);
    - no buttons, `session_id: ROUTINES_TAP`, `spoken: None`.
  - **The page.**
    - A "Routines" tab with a count, shown while joined to a main, as My Work's is.
    - It paints with `renderRoutines(host, view, now, deps)`, where `deps.invoke` maps every act to `routine_on` (the view has `phone: true`, so every row is another machine's).
    - It repaints each second while `anyRunning`.
    - A tap on a `ROUTINES_TAP` notification shows the Routines tab.

- [ ] **Step 1: Write the failing tests.**
  - `hub.rs`: `routines_from_the_main_reach_the_page_and_post_fresh_alerts_once`. `take_routines` with one machine holding a fresh alert gives one `sink.routines` call (`phone: true`, one machine in `others`) and one post. The same snapshot again gives a second `sink` call and no post.
  - `hub.rs`: `phone_caps_include_routines`.
  - `alerts.rs`: `a_routine_alert_posts_under_its_machine_and_opens_routines`, which checks the title, `session_id == ROUTINES_TAP`, `spoken == None`, and that the id is negative.
  - `src/mobile/routines-phone.test.ts`: a tap with `sessionId: "maya:routines"` shows the Routines tab, following the shape of the existing `MY_WORK_TAP` test.

- [ ] **Step 2: Run them and check that they fail.**
  Run: `cargo test -p maya-mobile routines && cargo test -p maya-mobile alerts::tests::a_routine_alert && pnpm vitest run src/mobile`
  Expected: FAIL.

- [ ] **Step 3: Implement it** as the Interfaces say.

- [ ] **Step 4: Run the tests and check that they pass.**
  Run: `cargo test -p maya-mobile && pnpm vitest run && pnpm tsc --noEmit && pnpm build:mobile`
  Expected: PASS.

- [ ] **Step 5: Commit.**
  `git commit -m "feat: the phone shows every machine's routines and can run, stop and answer them"`

---

### Task 8: The Gmail how-to, the spec record, the release

**Files:**
- Create: `docs/local-agent-gmail.md`
- Modify: `docs/superpowers/specs/2026-12-16-routines-design.md` (record 3b as built in 0.76.0 under §7, with this plan's rulings), `RELEASE_NOTES.md`, and the version files via `scripts/set-version.sh`

**Interfaces:** none.

- [ ] **Step 1: Write `docs/local-agent-gmail.md`.** It is a short page, under 80 lines, and makes no claims about specific third-party servers' flags that we haven't checked. It covers:
  - why the claude.ai Gmail connector doesn't help OpenCode;
  - option A: a Gmail MCP server with the user's own Google OAuth client (create a Desktop OAuth client in Google Cloud, enable the Gmail API, keep the client file on this machine);
  - option B: an IMAP MCP server with a Google app password (needs 2-step verification);
  - adding either to OpenCode's config on the machine that runs the routine (the `mcp` section of `opencode.json`), next to Maya's own server;
  - a sample routine's instructions: which labels to apply, what goes to My Work, when to use `ask_user`, and to send nothing;
  - the privacy note: with a local Ollama model, mail never leaves the machine.

  It ends by telling the reader to check each server's own README for its exact settings. Link it from `README.md` wherever `docs/relay.md` and `docs/chatterbox.md` are linked (or, if they are linked nowhere, from the routine form's help text is out of scope: leave it unlinked and say so in the report).

- [ ] **Step 2: Record 3b in the spec.** Under §7, add a "PR 3b (built in 0.76.0)" block listing the rulings at the top of this plan.

- [ ] **Step 3: Bump and write the notes.** Run `sh scripts/set-version.sh 0.76.0` and check that `git diff --stat` shows `Cargo.lock`. Add `# 0.76.0` with a `## New` group:
  - The Routines tab lists the routines of every machine in the group, and you can run, pause, resume, stop and answer them from any Maya.
  - The phone has a Routines tab: see every machine's routines and their questions, run, pause and stop them, and answer.
  - A machine that is away shows its routines greyed out.
  - A routine's banners and questions reach every Maya and the phone; only the main Maya speaks them.
  - The routine form says which machine runs the routine.
  - A new page in the docs explains how to give a local agent your Gmail.

- [ ] **Step 4: Verify everything.**
  Run: `cargo test --workspace && cargo build -p maya && pnpm vitest run && pnpm tsc --noEmit && pnpm build:mobile`
  Expected: all PASS.

- [ ] **Step 5: Commit.** Commit the docs as `docs: giving a local agent Gmail, and routines 3b in the spec`, then the release as `chore(release): 0.76.0`.
