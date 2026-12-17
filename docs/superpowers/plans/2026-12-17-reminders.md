# Reminders Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** My Work items can carry a due time; when it comes, every Maya shows a banner, the phone posts a notification, the main speaks it once, and the item sits at the top of My Work marked due with Done and Snooze. The brain sets one from "remind me Thursday at 3 to call the bank".

**Architecture:** `ActionItem` gains `due: Option<u64>` (unix ms, like every other time in `work/`), carried by the existing `Add` and `Edit` ops and the existing `Down::Work` snapshot, so no new capability. Local wall-clock text ("2026-12-18T15:00") is turned into ms in one place, `core/src/work/due.rs`, with `chrono`. Each Maya and the phone decide on their own copy which items have come due (`core/src/work/reminder.rs`), remembering what they already fired so each reminder fires once per due time. No model is involved.

**Tech Stack:** Rust (`core/`, `src-tauri/`, `hook/`, `mobile/`), new dependency `chrono`; TypeScript with vitest/jsdom (`src/`).

**Spec:** `docs/superpowers/specs/2026-12-16-routines-design.md`, §6 "Reminders" and §7 "Due times". PR 1a/1b shipped (0.72.0 #125, 0.73.0 #127).

## Global Constraints

- Due times are unix **milliseconds** (`crate::now_ms()`), like `created_at`. Local text is only at the edges (brain, tool server) and in the UI.
- `due` is optional everywhere and serialised with `#[serde(default, skip_serializing_if = "Option::is_none")]`, so an older Maya ignores it and older files still load (`StoredItem` too).
- Snooze choices are exactly **15 min**, **1 h**, **tomorrow at 09:00** (local). Snooze moves the due time with an `Edit` op.
- No repeat nagging: an item fires once per due time; it stays marked due until done, snoozed or deleted.
- Only the main (or a standalone Maya) speaks a reminder. Assistants and the phone show a banner/notification and never speak it.
- Reminders fire whatever `notify_on_awaiting` says (**ruling:** the user asked for them by name; that switch is about agents' asks). Muted means no sound and no speech; Focus means no speech.
- Spoken/written time in words: `"Thursday 18 Dec at 15:00"` (`%A %-d %b at %H:%M`).
- Wording says "this machine", never "this Mac". UI repaints use `morph` (CLAUDE.md lore). `data-pending` names carry the row id (`work-snooze:<id>`).
- Unix-only tests `#[cfg(unix)]`. The repo doesn't use `cargo fmt`.
- Version: `feat` → 0.73.0 → **0.74.0** with `sh scripts/set-version.sh 0.74.0` (check `Cargo.lock` changed), committed with a `# 0.74.0` section in `RELEASE_NOTES.md` as `chore(release): 0.74.0`.
- **Out of scope (rulings):** due times in the Add form (set them in the edit form or by voice); repeating reminders; the CLI; the brain editing a due time (she can add one; the user changes it in My Work).

## Review Focus

1. **Maya was closed or asleep when an item came due.** It fires once when she is back, not again on every restart (Task 2 `a_reminder_fires_once_across_a_restart`).
2. **Snoozed, then due again.** It fires again at the new time (Task 2 `a_snoozed_reminder_fires_again_at_its_new_time`).
3. **Done before it was due.** It never fires (Task 2 `a_closed_item_never_fires`).
4. **The brain gives a past time or text that isn't a time.** She is refused with a spoken reason and nothing is added (Task 3 `todo_add_refuses_a_past_or_unreadable_due`).
5. **The row turns due while the list is open, with no new snapshot.** The next paint marks it due and moves it to the top (Task 4 `a_row_turns_due_on_the_next_paint`).

---

### Task 1: Due times on action items

**Files:**
- Modify: `core/Cargo.toml` (`chrono = { version = "0.4", default-features = false, features = ["clock", "std"] }`), `core/src/work/mod.rs` (`pub mod due;`), `core/src/work/action.rs`, every literal `ActionItem { .. }` / `OpKind::Add { .. }` / `OpKind::Edit { .. }` in the workspace (add `due: None`)
- Create: `core/src/work/due.rs`
- Test: `mod tests` in both files

**Interfaces:**
- Produces:
  - `ActionItem.due: Option<u64>` (TS name `due`), also on `StoredItem` and through `From<StoredItem>`.
  - `OpKind::Add { .., due: Option<u64> }`; `OpKind::Edit { .., due: Option<Option<u64>> }` with `double_option` (absent leaves it, `null` clears).
  - `due::parse_in<Tz: chrono::TimeZone>(text: &str, tz: &Tz) -> Result<u64, String>` and `due::parse_local(text) -> Result<u64, String>` (`Local`). Accepts `YYYY-MM-DDTHH:MM`, optional `:SS`, `T` or a space. A time the clock skips → `Err("That time doesn't exist on this machine's clock.")`; an ambiguous one → the earlier; anything else unreadable → `Err("I couldn't read that time.")`.
  - `due::words_in<Tz>(ms: u64, tz: &Tz) -> String` and `due::words(ms) -> String` → `"Thursday 18 Dec at 15:00"`.
  - `due::check_future(due: u64, now: u64) -> Result<(), String>` → `Err("That time has already passed.")` when `due <= now`.

- [ ] **Step 1: Write the failing tests**

```rust
// due.rs, with let utc = chrono::Utc;
#[test] fn parses_local_text_in_a_zone() {
    assert_eq!(parse_in("2026-12-18T15:00", &utc), Ok(1_797_606_000_000));
    assert_eq!(parse_in("2026-12-18 15:00:30", &utc), Ok(1_797_606_030_000));
    let plus1 = chrono::FixedOffset::east_opt(3600).unwrap();
    assert_eq!(parse_in("2026-12-18T16:00", &plus1), Ok(1_797_606_000_000));
    assert_eq!(parse_in("Thursday at 3", &utc), Err("I couldn't read that time.".into()));
}
#[test] fn says_a_time_in_words() {
    assert_eq!(words_in(1_797_606_000_000, &utc), "Friday 18 Dec at 15:00");
}
#[test] fn a_past_time_is_refused() {
    assert_eq!(check_future(10, 10), Err("That time has already passed.".into()));
    assert_eq!(check_future(11, 10), Ok(()));
}
// action.rs
#[test] fn an_add_and_an_edit_carry_the_due_time() {
    // add with due Some(5_000) → item.due == Some(5_000);
    // edit with due Some(Some(9_000)) → Some(9_000); due None (absent) leaves it; Some(None) clears it.
}
#[test] fn an_item_without_due_reads_and_writes_as_before() {
    // serde_json of an item with due None has no "due" key; an old JSON item (no "due") reads with due None.
}
```

(The numbers are checked: 2026-12-18 15:00 UTC is 1_797_606_000 s and a Friday. The spec's "Thursday 18 Dec" shows the format only.)

- [ ] **Step 2: Run them to see them fail** — `cargo test -p maya-core work::` → FAIL (no `due`).
- [ ] **Step 3: Implement** the field, the ops (`apply` sets `due` on Add and on Edit when present), `due.rs`, and `due: None` in every literal the compiler names (`cargo build --workspace --all-targets` lists them; also `core/examples/*_probe.rs` compile only on their own OS — grep them).
- [ ] **Step 4: Run** `cargo test -p maya-core` → PASS; `cargo check --workspace --all-targets` and `cargo check -p maya-mobile --target aarch64-linux-android` → clean (chrono's `clock` needs to build for Android).
- [ ] **Step 5: Commit** `feat: My Work items can carry a due time`.

### Task 2: Reminders fire on every Maya; the main speaks once

**Files:**
- Create: `core/src/work/reminder.rs` (+ `pub mod reminder;`)
- Modify: `src-tauri/src/work_app.rs` (`tick`, new `fire_reminders`, `work_edit` gains `due`, new command `work_due`), `src-tauri/src/lib.rs` (`reminder_rules`, `reminder_announcement`, register `work_due`)
- Test: `reminder.rs` and `lib.rs` `mod tests`

**Interfaces:**
- Consumes: `ActionItem.due`, `OpKind::Edit { due }`, `due::words`.
- Produces:
  - `reminder::is_due(item: &ActionItem, now: u64) -> bool`: open (`closed.is_none()`) and `due <= now`.
  - `reminder::Fired` (serde map item id → the due it fired for), `reminder::path(claude_dir: &Path) -> PathBuf` = `<claude>/maya/reminders.json`, `Fired::load(path) -> Fired` (missing or unreadable → empty), `Fired::save(&self, path) -> io::Result<()>` (private atomic write as `work::store::save` does).
  - `reminder::to_fire(items: &[ActionItem], fired: &mut Fired, now: u64) -> Vec<ActionItem>`: the due items whose recorded due differs from theirs, recorded; ids no longer in `items` are dropped from `fired`.
  - `reminder::Lines { title, body, spoken }` and `reminder::lines(fire: &[ActionItem]) -> Lines`: one item → `("Reminder", title, "Reminder: <title>.")`; several → `("<n> reminders", titles joined by ", ", "You have <n> reminders: <titles joined by ", ">.")`.
  - `lib.rs`: `reminder_announcement(assistant: bool, speak_on: bool, muted: bool, focus: bool) -> (bool /*speak*/, bool /*banner sound*/)` and `reminder_rules(app) -> Announce` (as `quiet_rules`, but never `None`, and never speaking on an assistant).
  - Tauri: `work_edit(id, title, detail, link, due: Option<u64>)` (sends `Some(due)`, so `null` clears); `work_due(id: String, due: u64)` → an `Edit` with only `due` set, through `submit`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_due_item_fires_once() { /* due 100; to_fire(now 99) empty; now 100 → [it]; again → empty */ }
#[test] fn a_reminder_fires_once_across_a_restart() { /* fire, save to a tempdir, load, to_fire again → empty */ }
#[test] fn a_snoozed_reminder_fires_again_at_its_new_time() { /* fired at due 100; due → 200; now 150 empty; now 200 → [it] */ }
#[test] fn a_closed_item_never_fires() { /* closed Done, due 100, now 500 → empty */ }
#[test] fn fired_forgets_items_that_are_gone() { /* fired has "x"; items without "x" → fired no longer has it */ }
#[test] fn lines_for_one_and_several() { /* exact strings above */ }
// lib.rs
#[test] fn only_the_main_speaks_a_reminder() {
    assert_eq!(reminder_announcement(true, true, false, false), (false, true));
    assert_eq!(reminder_announcement(false, true, false, false), (true, true));
    assert_eq!(reminder_announcement(false, true, true, false), (false, false));
    assert_eq!(reminder_announcement(false, true, false, true), (false, true));
}
```

- [ ] **Step 2: Run** `cargo test -p maya-core reminder` and `cargo test -p maya only_the_main` → FAIL.
- [ ] **Step 3: Implement.** `fire_reminders(app, now)` runs in `tick` on every role over the items this Maya holds (its own, or the mirrored copy): `to_fire` under the work lock, save `Fired` and release the lock, then `reminder_rules`, `notify::banner(lines.title, "", lines.body, a.banner_sound, BannerClick::MyWork)`, `a.say(lines.spoken)` when `a.speak`, a `log::line("work", ..)`, and emit the My Work view the way `refresh` does so the row moves up. Keep `Fired` in `WorkService`, loaded once at start.
- [ ] **Step 4: Run** `cargo test -p maya-core && cargo test -p maya` → PASS.
- [ ] **Step 5: Commit** `feat: reminders fire on every Maya and the main speaks them`.

### Task 3: The brain and agents set due times

**Files:**
- Modify: `core/src/interpreter.rs` (`ACTIONS` `todo_add` line, `validate_todo_add`, `todo_refusal` callers, the quick interpreter's prompt builder near line 118), `core/src/brain/prompt.rs` (`turn` gains a now line; guidance), `core/src/brain/notes.rs` (`item_line` shows due), `src-tauri/src/work_app.rs` (`maya_add_op` reads `due`), `src-tauri/src/listener.rs` (`spoken_for` `todo_add`), `src-tauri/src/brain_app.rs` (passes the now line), `hook/src/mcp.rs` (schemas and parsing)
- Test: those files' `mod tests`

**Interfaces:**
- Consumes: `due::{parse_local, words, check_future}`.
- Produces:
  - `ACTIONS` `todo_add` gains `"due":"<YYYY-MM-DDTHH:MM local time, for a reminder>"`. The brain guidance adds: `For a reminder ("remind me Thursday at 3 to call the bank"), add the item with "due".`
  - `validate_todo_add` accepts `due` as that text or as a number of ms (a relayed action is validated twice), refuses with `parse`/`check_future`'s message against `crate::now_ms()`, and outputs `"due": <ms>`.
  - `due::now_line(now: u64) -> String` (in `due.rs`) = `"It is now Thursday 17 Dec at 10:54 (this machine's local time)."` (format via `words`), added as the first line of `prompt::turn`'s output (new param `now: &str`) and of the quick interpreter's prompt.
  - `notes::item_line(id, title, due: Option<u64>)` → `id · "title" · due Friday 18 Dec at 15:00` when set; callers pass `item.due`.
  - `spoken_for` `todo_add` with due → `"Adding to your list: <title>, due <words>."` (the time repeated in words).
  - MCP: `add_action_item` and `update_action_item` gain `due` (`string|null`, described as `"Local date and time it is due, YYYY-MM-DDTHH:MM; null clears it (update)"`). Add refuses a past time; update refuses a past time when it sets one.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn todo_add_takes_a_due_time() {
    // {"kind":"todo_add","title":"Call the bank","due":"2100-01-07T15:00"} validates to a "due" number
    // equal to due::parse_local("2100-01-07T15:00"); the same action with that number validates the same.
}
#[test] fn todo_add_refuses_a_past_or_unreadable_due() {
    // "due":"2000-01-01T09:00" → Err("That time has already passed."); "due":"Thursday" → Err("I couldn't read that time.")
}
#[test] fn the_turn_starts_with_the_time() { /* prompt::turn(.., "It is now …") starts with it */ }
#[test] fn an_item_line_shows_its_due_time() { /* item_line("a1","t",Some(ms)) ends with " · due <words(ms)>" */ }
// hook/src/mcp.rs
#[test] fn add_action_item_carries_due() { /* the op written has due == parse_local(..) */ }
#[test] fn add_action_item_refuses_a_past_due() { /* tool error text "That time has already passed." */ }
```

- [ ] **Step 2: Run** `cargo test -p maya-core interpreter brain::` and `cargo test -p maya-hook` → FAIL.
- [ ] **Step 3: Implement** as above.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `feat: the brain and agents set reminders`.

### Task 4: My Work shows due times, with Snooze

**Files:**
- Create: `src/due.ts`, `src/due.test.ts`
- Modify: `src/types.ts` (`ActionItem.due?: number | null`), `src/mywork-model.ts` (row `due`, `isDue`, sort), `src/mywork.ts` (meta label, `is-due` class, Snooze buttons, edit-form Due field, `saveEdit`), `src/styles.css`
- Test: `src/mywork-model.test.ts`, `src/mywork.test.ts`, `src/due.test.ts`

**Interfaces:**
- Consumes: Tauri `work_due(id, due)`, `work_edit(id, title, detail, link, due)` (Task 2; Task 5 adds the phone's).
- Produces:
  - `dueLabel(due: number, now: number): string` → `"today 15:00"`, `"tomorrow 15:00"`, else `"Fri 18 Dec 15:00"` (local).
  - `snoozeChoices(now: number): { key: "15m" | "1h" | "tomorrow"; label: string; due: number }[]` → `now + 15 min` ("15 min"), `now + 1 h` ("1 h"), next local day 09:00 ("Tomorrow 09:00").
  - `toInputValue(ms: number): string` / `fromInputValue(s: string): number | null` for `<input type="datetime-local">`.
  - Row: `due: number | null`, `isDue: boolean` (open and `due <= now`). Sort: due rows first by `due` ascending, then the rest as today.
  - DOM: the due label in the row meta as `.todo-due` (`.is-due` on the row when due); on a due row, buttons `todo-snooze` with `data-snooze="15m|1h|tomorrow"` (pending `work-snooze:<id>`), next to the tick (Done). The edit form gains `input.todo-due-input` (empty clears).

- [ ] **Step 1: Write the failing tests**

```ts
it("labels today, tomorrow and later", ...);               // dueLabel
it("offers 15 min, 1 h and tomorrow at 09:00", ...);        // snoozeChoices, tomorrow 09:00 local
it("puts due rows first, earliest due first", ...);         // buildTodo
it("a_row_turns_due_on_the_next_paint", ...);               // renderMyWork with now < due, then now >= due: .is-due, first row
it("snooze sends work_due with the chosen time", ...);      // click data-snooze="1h" → invoke("work_due", {id, due: now + 3_600_000})
it("the edit form sets and clears the due time", ...);      // saveEdit → work_edit with due number / null
```

- [ ] **Step 2: Run** `pnpm vitest run src/due.test.ts src/mywork` → FAIL.
- [ ] **Step 3: Implement** with `morph` repaints and `waits(b, key)` for the pending name.
- [ ] **Step 4: Run** `pnpm test && pnpm tsc --noEmit` → PASS.
- [ ] **Step 5: Commit** `feat: My Work shows due times, with Snooze`.

### Task 5: The phone

**Files:**
- Modify: `mobile/src/commands.rs` (`work_edit` gains `due: Option<u64>`, new `work_due(hub, id, due)`, registered where the others are), `mobile/src/hub.rs` (`work_due`, `Fired` in memory, `check_due`, a ticker thread started with the client), `mobile/src/alerts.rs` (`reminder_post`), `src/mobile/*` (the phone's invoke of `work_due` / `work_edit` if it goes through a separate bridge)
- Test: `mobile/src/hub.rs` / `alerts.rs` tests, `src/mobile/mywork-phone.test.ts`

**Interfaces:**
- Consumes: `reminder::{to_fire, lines, Fired}`, `ActionItem.due`.
- Produces:
  - `alerts::reminder_post(fire: &[ActionItem]) -> Post`: `lines(fire)` as title/body, id `work_notification_id(<first item id>)`, `session_id: MY_WORK_TAP`, `spoken: None` (the phone never speaks a reminder).
  - `Hub::check_due(&self, now: u64)`: `to_fire` over the held snapshot (or the last list while the link is down) against an in-memory `Fired`; posts `reminder_post` for what fires and repaints My Work. **Ruling:** the phone's `Fired` is in memory, so restarting the app may post an overdue reminder once more — cheap, and the phone keeps no list on disk today.
  - A thread calling `check_due(now_ms())` every **15 s**, started next to `start_client`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn the_phone_posts_a_reminder_once_and_says_nothing() {
    // hub holding a snapshot with an item due at 100: check_due(100) posts one Post with spoken None;
    // check_due(200) posts nothing.
}
#[test] fn the_phone_reminds_from_its_last_list_while_away() { /* link down, LAST_LIST has the due item → posts */ }
```
```ts
it("snooze on the phone sends work_due", ...);
```

- [ ] **Step 2: Run** `cargo test -p maya-mobile` and `pnpm vitest run src/mobile` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p maya-mobile && pnpm test` → PASS; `cargo check -p maya-mobile --target aarch64-linux-android` clean.
- [ ] **Step 5: Commit** `feat: the phone shows and posts reminders`.

### Task 6: Release

**Files:** `RELEASE_NOTES.md`, version files via `scripts/set-version.sh`, `docs/superpowers/specs/2026-12-16-routines-design.md` (mark PR 2 built, as PR 1b was recorded)

- [ ] **Step 1:** `sh scripts/set-version.sh 0.74.0`; confirm `Cargo.lock` changed.
- [ ] **Step 2:** `# 0.74.0` / `## New` bullets in plain words: due times on My Work items (set in the edit form or by asking Maya "remind me…"); when one comes due, a banner on every Maya and a phone notification, spoken once by the main; due items at the top with Done and Snooze (15 min, 1 h, tomorrow at 09:00); agents' `add_action_item` / `update_action_item` take a due time.
- [ ] **Step 3:** `cargo test --workspace && pnpm test && pnpm tsc --noEmit` → PASS.
- [ ] **Step 4: Commit** `chore(release): 0.74.0` (spec note as its own `docs:` commit).
