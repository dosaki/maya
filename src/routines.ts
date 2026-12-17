// The Routines tab: what runs on a schedule on this machine, the questions
// its runs asked ("Waiting for you"), each routine's history and logs. The
// data comes from `routines_app.rs` (the "routines" event and
// `routines_view`); this file paints it with `morph` and turns clicks into
// commands. One delegated listener per pane, so a repaint keeps its nodes.
// Anything a run or the user wrote is only ever set as text.

import { customLabel } from "./agent-picker";
import { formatAge } from "./format";
import { harnessLabel } from "./harness";
import { morph } from "./morph";
import { pending, pendingName } from "./pending";
import type { CustomAgent, Routine, RoutineQuestion, RoutineRow, RoutinesView, RunOutcome, RunRecord } from "./types";

export interface RoutinesDeps {
  /** A Tauri command. */
  invoke(cmd: string, args?: Record<string, unknown>): Promise<unknown>;
  /** Opens the routine form (Task 6): with a routine to edit it, with null for a new one. */
  openForm(routine: Routine | null): void;
  toast(text: string): void;
  /** This machine's custom agents, for naming a routine's agent. */
  customAgents?(): CustomAgent[];
}

const MARK: Record<RunOutcome, string> = { running: "⟳", done: "✓", failed: "✗", timedOut: "⏱", stopped: "■", skipped: "↷" };
const OUTCOME_WORD: Record<RunOutcome, string> = { running: "running", done: "done", failed: "failed", timedOut: "timed out", stopped: "stopped", skipped: "skipped" };
const WEEKDAY = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

interface Page {
  view: RoutinesView;
  now: number;
  deps: RoutinesDeps;
  /** Routines whose History is open, with the runs last fetched (and the last run they were fetched for). */
  open: Map<string, { runs: RunRecord[]; stamp: string }>;
  /** Runs whose log is open, by `<routine>/<run>`, with its text once it arrived. */
  logs: Map<string, string | null>;
}

const pages = new WeakMap<HTMLElement, Page>();

/** Whether any routine runs now: the app repaints each second then, so the timer ticks. */
export function anyRunning(view: RoutinesView | null): boolean {
  return !!view?.routines.some((r) => r.running);
}

/** The number the tab shows: the questions waiting for the user. */
export function waitingCount(view: RoutinesView | null): number {
  return view?.waiting.length ?? 0;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className?: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (className) e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
}

function button(label: string, act: string, data: Record<string, string>, pendingName?: string): HTMLButtonElement {
  const b = el("button", "routines__btn", label);
  b.type = "button";
  b.dataset.act = act;
  for (const [k, v] of Object.entries(data)) b.setAttribute(`data-${k}`, v);
  if (pendingName) b.setAttribute("data-pending", pendingName);
  return b;
}

const two = (n: number) => String(n).padStart(2, "0");
const clock = (ms: number) => `${two(new Date(ms).getHours())}:${two(new Date(ms).getMinutes())}`;

/** `HH:MM` for a time today, `Fri 09:00` for another day. */
function when(ms: number, now: number): string {
  const d = new Date(ms);
  const n = new Date(now);
  const today = d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate();
  return today ? clock(ms) : `${WEEKDAY[d.getDay()]} ${clock(ms)}`;
}

function timer(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const m = Math.floor(s / 60);
  return m > 0 ? `${m}m ${s % 60}s` : `${s}s`;
}

function agentText(page: Page, r: Routine): string {
  const custom = r.custom ? page.deps.customAgents?.().find((c) => c.id === r.custom) : undefined;
  const name = custom ? customLabel(custom) : harnessLabel(r.agent);
  return r.model ? `${name} · ${r.model}` : name;
}

function outcomeLine(run: RunRecord, now: number): string {
  const text = run.outcome === "failed" || run.outcome === "timedOut" ? (run.error ?? run.summary) : (run.summary ?? run.error);
  const head = `${MARK[run.outcome]} ${formatAge(run.started, now)} ago`;
  return text ? `${head} · ${text}` : head;
}

function questionCard(page: Page, q: RoutineQuestion): HTMLElement {
  const name = page.view.routines.find((r) => r.routine.id === q.routine)?.routine.name ?? q.routine;
  const card = el("div", "routines__question");
  card.dataset.key = q.id;
  const head = el("div", "routines__qhead");
  head.append(el("strong", undefined, name), el("span", undefined, ` · “${q.question}”`));
  const options = el("div", "routines__qoptions");
  for (const o of q.options) options.append(button(o, "answer", { q: q.id, answer: o }, `routine-answer:${q.id}`));
  const reply = el("div", "routines__qreply");
  const input = el("input", "routines__reply");
  input.type = "text";
  input.placeholder = "Reply in your own words";
  input.setAttribute("aria-label", `Reply to ${name}`);
  input.dataset.q = q.id;
  reply.append(input, button("Send", "send", { q: q.id }, `routine-answer:${q.id}`), button("Dismiss", "dismiss", { q: q.id }, `routine-dismiss:${q.id}`));
  card.append(head, options, reply);
  return card;
}

function runItem(page: Page, routine: string, run: RunRecord): HTMLElement {
  const wrap = el("div", "routines__runwrap");
  wrap.dataset.key = run.id;
  const head = el("div", "routines__run");
  head.dataset.act = "log";
  head.dataset.routine = routine;
  head.dataset.run = run.id;
  head.title = "Show the log";
  const parts = [`${MARK[run.outcome]} ${OUTCOME_WORD[run.outcome]}`, `${when(run.started, page.now)}${run.late ? " (late)" : ""}`];
  if (run.costUsd != null) parts.push(`$${run.costUsd.toFixed(2)}`);
  head.append(el("span", "routines__runhead", parts.join(" · ")));
  const text = run.outcome === "failed" || run.outcome === "timedOut" ? (run.error ?? run.summary) : (run.summary ?? run.error);
  if (text) head.append(el("span", "routines__runsummary", text));
  wrap.append(head);
  if (run.notes.length > 0) {
    const notes = el("ul", "routines__notes");
    for (const n of run.notes) notes.append(el("li", undefined, n));
    wrap.append(notes);
  }
  const key = `${routine}/${run.id}`;
  if (page.logs.has(key)) wrap.append(el("pre", "routines__log", page.logs.get(key) ?? "Loading…"));
  return wrap;
}

function rowItem(page: Page, row: RoutineRow): HTMLElement {
  const r = row.routine;
  const item = el("div", "routines__row");
  item.dataset.key = r.id;
  const line = el("div", "routines__line");
  const dot = el("span", `routines__dot${r.enabled ? "" : " routines__dot--off"}`, r.enabled ? "●" : "◌");
  dot.title = r.enabled ? "On" : "Paused";
  const title = el("div", "routines__title");
  title.append(el("strong", "routines__name", r.name), el("span", "routines__agent", agentText(page, r)));
  line.append(dot, title);

  const facts = el("div", "routines__facts");
  facts.append(el("span", "routines__schedule", row.scheduleText));
  if (row.running) facts.append(el("span", "routines__running", `⟳ running ${timer(page.now - row.running.started)}`));
  else if (row.last) facts.append(el("span", `routines__last routines__last--${row.last.outcome}`, outcomeLine(row.last, page.now)));
  if (!row.running && row.next != null) facts.append(el("span", "routines__next", `next ${when(row.next, page.now)}`));
  if (row.failures >= 3) facts.append(el("span", "routines__failing", `${row.failures} failures in a row`));

  const actions = el("div", "routines__actions");
  if (row.running) actions.append(button("Stop", "stop", { id: r.id }, `routine-stop:${r.id}`));
  else actions.append(button("Run now", "run", { id: r.id }, `routine-run:${r.id}`));
  actions.append(
    button(r.enabled ? "Pause" : "Resume", "pause", { id: r.id }, `routine-pause:${r.id}`),
    button("History", "history", { id: r.id }),
    button("Edit", "edit", { id: r.id }),
  );
  item.append(line, facts, actions);

  const open = page.open.get(r.id);
  if (open) {
    const hist = el("div", "routines__history");
    if (open.runs.length === 0) hist.append(el("p", "routines__none", "No runs yet."));
    for (const run of open.runs) hist.append(runItem(page, r.id, run));
    item.append(hist);
  }
  return item;
}

function section(title: string, cls: string): HTMLElement {
  const s = el("section", `routines__section ${cls}`);
  s.append(el("h2", "routines__heading", title));
  return s;
}

function paint(root: HTMLElement, page: Page): void {
  const fresh = el("div", "routines");
  const head = el("div", "routines__header");
  head.append(el("h2", "routines__title-main", "Routines"), button("New routine", "new", {}));
  fresh.append(head);
  if (!page.view.scheduler) fresh.append(el("p", "routines__elsewhere", "Another Maya on this machine runs these routines."));
  if (page.view.waiting.length > 0) {
    const s = section(`Waiting for you (${page.view.waiting.length})`, "routines__waiting");
    for (const q of page.view.waiting) s.append(questionCard(page, q));
    fresh.append(s);
  }
  const here = section("This machine", "routines__here");
  if (page.view.routines.length === 0) here.append(el("p", "routines__empty", "No routines yet. A routine runs an agent on a schedule on this machine."));
  for (const row of page.view.routines) here.append(rowItem(page, row));
  fresh.append(here);
  const old = root.querySelector(":scope > .routines");
  if (old) morph(old, fresh);
  else root.append(fresh);
  pending.apply(root);
}

async function loadHistory(root: HTMLElement, page: Page, id: string, stamp: string): Promise<void> {
  try {
    const runs = (await page.deps.invoke("routine_history", { id })) as RunRecord[];
    if (page.open.has(id)) page.open.set(id, { runs, stamp });
  } catch (e) {
    page.deps.toast(String(e));
    page.open.delete(id);
  }
  paint(root, page);
}

async function loadLog(root: HTMLElement, page: Page, id: string, run: string): Promise<void> {
  const key = `${id}/${run}`;
  if (page.logs.has(key)) {
    page.logs.delete(key);
    paint(root, page);
    return;
  }
  page.logs.set(key, null);
  paint(root, page);
  try {
    page.logs.set(key, ((await page.deps.invoke("routine_log", { id, run })) as string) || "(The log is empty.)");
  } catch (e) {
    page.logs.set(key, String(e));
  }
  paint(root, page);
}

async function command(root: HTMLElement, page: Page, name: string | undefined, cmd: string, args: Record<string, unknown>): Promise<void> {
  try {
    await pending.run(name, () => page.deps.invoke(cmd, args));
  } catch (e) {
    page.deps.toast(String(e));
  }
  paint(root, page);
}

function onClick(root: HTMLElement, page: Page, target: Element): void {
  const b = target.closest<HTMLElement>("[data-act]");
  if (!b || !root.contains(b) || (b instanceof HTMLButtonElement && b.disabled)) return;
  const act = b.dataset.act;
  const id = b.dataset.id ?? "";
  const name = pendingName(b);
  switch (act) {
    case "new":
      return page.deps.openForm(null);
    case "edit": {
      const row = page.view.routines.find((r) => r.routine.id === id);
      return row ? page.deps.openForm(row.routine) : undefined;
    }
    case "run":
      return void command(root, page, name, "routine_run_now", { id });
    case "stop":
      return void command(root, page, name, "routine_stop", { id });
    case "pause": {
      const row = page.view.routines.find((r) => r.routine.id === id);
      return row ? void command(root, page, name, "routine_set_enabled", { id, enabled: !row.routine.enabled }) : undefined;
    }
    case "answer":
      return void command(root, page, name, "routine_answer", { id: b.dataset.q ?? "", answer: b.dataset.answer ?? "" });
    case "send": {
      const q = b.dataset.q ?? "";
      const input = [...root.querySelectorAll<HTMLInputElement>("input.routines__reply")].find((i) => i.dataset.q === q);
      const answer = input?.value.trim() ?? "";
      if (!answer) return input?.focus();
      return void command(root, page, name, "routine_answer", { id: q, answer }).then(() => {
        if (input && !page.view.waiting.some((w) => w.id === q)) input.value = "";
      });
    }
    case "dismiss":
      return void command(root, page, name, "routine_dismiss", { id: b.dataset.q ?? "" });
    case "history":
      if (page.open.delete(id)) return paint(root, page);
      page.open.set(id, { runs: [], stamp: stampOf(page.view, id) });
      paint(root, page);
      return void loadHistory(root, page, id, stampOf(page.view, id));
    case "log":
      return void loadLog(root, page, b.dataset.routine ?? "", b.dataset.run ?? "");
  }
}

/** What changes when a routine has a new run or a run ends: an open history refetches when it does. */
function stampOf(view: RoutinesView, id: string): string {
  const row = view.routines.find((r) => r.routine.id === id);
  return `${row?.last?.id ?? ""}:${row?.last?.outcome ?? ""}:${row?.running?.run ?? ""}`;
}

function onKey(root: HTMLElement, ev: KeyboardEvent): void {
  const t = ev.target;
  if (ev.key !== "Enter" || !(t instanceof HTMLInputElement) || !t.classList.contains("routines__reply")) return;
  ev.preventDefault();
  [...root.querySelectorAll<HTMLElement>('[data-act="send"]')].find((b) => b.dataset.q === t.dataset.q)?.click();
}

/**
 * Paints the Routines tab into `root`: Waiting for you, then a row per
 * routine on this machine, each with its History. `now` is the clock for
 * ages and the running timer; call again each second while one runs.
 */
export function renderRoutines(root: HTMLElement, view: RoutinesView, now: number, deps: RoutinesDeps): void {
  let page = pages.get(root);
  if (!page) {
    page = { view, now, deps, open: new Map(), logs: new Map() };
    pages.set(root, page);
    const p = page;
    root.addEventListener("click", (ev) => onClick(root, p, ev.target as Element));
    root.addEventListener("keydown", (ev) => onKey(root, ev));
  }
  page.view = view;
  page.now = now;
  page.deps = deps;
  // A routine that went away takes its open history with it.
  for (const id of [...page.open.keys()]) if (!view.routines.some((r) => r.routine.id === id)) page.open.delete(id);
  for (const [id, h] of page.open) {
    const stamp = stampOf(view, id);
    if (h.stamp !== stamp) {
      page.open.set(id, { ...h, stamp });
      void loadHistory(root, page, id, stamp);
    }
  }
  paint(root, page);
}
