import { harnessLabel } from "./harness";
import { prRef } from "./types";
import type { NewSessionPreset } from "./newsession";
import type { ActionItem, ActionSource, Card, CreatedBy, DeploymentRun, Harness, ReviewMark, ReviewPr, WorkView } from "./types";

export type TodoKind = "action" | "review" | "myPr" | "deployment";

export type OpenTarget =
  | { kind: "card"; card: Card }
  | { kind: "history"; machine: string | null; dir: string; harness: Harness; session: string };

export interface TodoRow {
  key: string;
  kind: TodoKind;
  title: string;
  /** The parts shown after the coloured type label (who or where). */
  line: string[];
  /** Epoch ms the row's age counts from; for a done row, when it was done. */
  age: number;
  done: null | { at: number; why?: string; auto: boolean };
  tickable: boolean;
  tickHint?: string;
  review?: ReviewMark;
  link?: string;
  /** An action item's detail; what a search also looks through. */
  detail?: string;
  actionId?: string;
  /** When an action item comes due (epoch ms); null for none and for every other row. */
  due: number | null;
  /** Open and past its due time: sorts first and offers Snooze. */
  isDue: boolean;
  pr?: ReviewPr;
  run?: DeploymentRun;
  session?: OpenTarget;
  /** The agent session an action item came from; what `openSession` reads. */
  source?: ActionSource;
}

/** Each row's coloured type label. */
export const TODO_TYPE: Record<TodoKind, string> = { action: "Action item", review: "Review", myPr: "Your PR", deployment: "Deployment" };

export const TICK_HINT = {
  review: "Ticks itself when you submit your review",
  myPr: "Ticks itself when the PR is merged or closed",
  deployment: "Ticks itself when the deployment is answered",
} as const;

/** An item done this recently still shows. */
const DONE_SHOWN_MS = 86_400_000;

function who(by: CreatedBy): string {
  if (by.kind === "maya") return "Maya";
  if (by.kind === "you") return "You";
  const h = harnessLabel(by.harness);
  return by.label ? `${h} in ${by.label}` : h;
}

function host(link: string): string | null {
  try {
    return new URL(link).host || null;
  } catch {
    return null;
  }
}

/** `line`, then " · from <who>" when there is someone to name. */
function from(line: string, who: string): string {
  return who.trim() ? `${line} · from ${who.trim()}` : line;
}

function time(iso: string): number {
  const t = Date.parse(iso);
  return Number.isFinite(t) ? t : 0;
}

function actionRow(a: ActionItem, now: number): TodoRow | null {
  let done: TodoRow["done"] = null;
  if (a.closed) {
    if (a.closed.how !== "done" || now - a.closed.at >= DONE_SHOWN_MS) return null;
    done = { at: a.closed.at, auto: false };
  }
  const line = [who(a.createdBy)];
  const h = a.link ? host(a.link) : null;
  if (h) line.push(h);
  const row: TodoRow = { key: `action:${a.id}`, kind: "action", title: a.title, line, age: done ? done.at : a.createdAt, done, tickable: true, actionId: a.id, due: a.due ?? null, isDue: !done && a.due != null && a.due <= now };
  if (a.link) row.link = a.link;
  if (a.detail?.trim()) row.detail = a.detail;
  if (a.source) row.source = a.source;
  return row;
}

function prRow(p: ReviewPr): TodoRow | null {
  const base = { title: p.title, age: time(p.updatedAt), done: null, tickable: false, link: p.url, pr: p, due: null, isDue: false };
  if (p.reasons.includes("review") && p.myReview === null) {
    return { ...base, key: p.url, kind: "review", line: [from(`${p.repo} ${prRef(p)}`, p.author)], tickHint: TICK_HINT.review };
  }
  if (p.reasons.includes("assigned") && (p.prReview === "approved" || p.prReview === "changesRequested")) {
    return { ...base, key: p.url, kind: "myPr", line: [from(`${p.repo} ${prRef(p)}`, p.prReviewers.join(", "))], review: p.prReview, tickHint: TICK_HINT.myPr };
  }
  return null;
}

function runRow(r: DeploymentRun): TodoRow {
  const envs = r.wait.kind === "approval" ? r.wait.environments.map((e) => e.name).join(", ") : "";
  return {
    key: String(r.runId),
    kind: "deployment",
    title: envs ? `${r.title} to ${envs}` : r.title,
    line: [from(`${r.repo} · ${r.branch}`, r.actor)],
    age: time(r.since),
    done: null,
    tickable: false,
    due: null,
    isDue: false,
    tickHint: TICK_HINT.deployment,
    link: r.url,
    run: r,
  };
}

/** What a click on an action item shows until its command answers, by action id. */
export type Overlay = Map<string, "done" | "open" | "deleted">;

/** `view` with each overlaid action item closed (done or deleted, by you, `now`) or reopened. */
export function withOverlay(view: WorkView, overlay: Overlay, now: number): WorkView {
  if (overlay.size === 0) return view;
  const actions = view.snapshot.actions.map((a): ActionItem => {
    const mark = overlay.get(a.id);
    if (!mark) return a;
    return { ...a, closed: mark === "open" ? null : { how: mark, by: { kind: "you" }, at: now } };
  });
  return { ...view, snapshot: { ...view.snapshot, actions } };
}

/** Whether `view` already shows action `id` as `mark` says: done, open, or deleted (or no longer listed). */
export function settled(view: WorkView, id: string, mark: "done" | "open" | "deleted"): boolean {
  const a = view.snapshot.actions.find((x) => x.id === id);
  if (mark === "deleted") return !a || a.closed?.how === "deleted";
  if (!a) return false;
  return mark === "open" ? a.closed == null : a.closed?.how === "done";
}

/** The rows of the To do list: open ones due first, then newest first, then those done in the last day, most recently done first. */
export function buildTodo(view: WorkView, board: Card[], now: number): TodoRow[] {
  const s = view.snapshot;
  const open: TodoRow[] = [];
  const done: TodoRow[] = [];
  for (const a of s.actions) {
    const r = actionRow(a, now);
    if (r) (r.done ? done : open).push(r);
  }
  for (const p of s.prs) {
    const r = prRow(p);
    if (r) open.push(r);
  }
  for (const d of s.deployments) open.push(runRow(d));
  const openKeys = new Set(open.map((r) => r.key));
  for (const d of s.recent) {
    if (openKeys.has(d.key)) continue; // it came back: the open row wins
    if (now - d.at >= DONE_SHOWN_MS) continue;
    done.push({ key: d.key, kind: d.kind, title: d.title, line: [d.line], age: d.at, done: { at: d.at, why: d.why, auto: true }, tickable: false, due: null, isDue: false });
  }
  // Due rows first, the earliest due first; the rest newest first.
  open.sort((a, b) => (a.isDue === b.isDue ? (a.isDue ? (a.due ?? 0) - (b.due ?? 0) : b.age - a.age) : a.isDue ? -1 : 1));
  done.sort((a, b) => (b.done?.at ?? 0) - (a.done?.at ?? 0));
  const rows = [...open, ...done];
  for (const r of rows) {
    const t = openSession(r, board);
    if (t) r.session = t;
  }
  return rows;
}

/**
 * Where a row's Open session button goes: an action item's session when it is a card on the board
 * (on the same machine when both are known), else its history; a Your PR row's card by PR url.
 */
export function openSession(row: TodoRow, board: Card[]): OpenTarget | null {
  if (row.kind === "myPr") {
    const url = row.pr?.url ?? row.key;
    if (!url) return null;
    const c = board.find((c) => c.pr?.url === url);
    return c ? { kind: "card", card: c } : null;
  }
  if (row.kind !== "action") return null;
  const src = row.source;
  if (!src?.session) return null;
  const card = board.find((c) => c.sessionId === src.session && (!c.machine || !src.machine || c.machine === src.machine));
  if (card) return { kind: "card", card };
  return { kind: "history", machine: src.machine || null, dir: src.dir, harness: src.harness, session: src.session };
}

/** The prompt Start gives an agent for an action item when Settings leaves it blank. */
export const DEFAULT_ACTION_PROMPT =
  "Work on this item from my to-do list.\n\nTask: {title}\nDetails: {detail}\nLink: {link}\n\n" +
  'Look into it, make the change, and check that it works. When it is done, mark it done with Maya\'s complete_action_item tool (id "{id}").';

const ITEM_PLACES = ["{title}", "{detail}", "{link}"];

/** The item's own words: its title, detail and link, each that is given. */
function itemText(item: ActionItem): string {
  return [item.title, item.detail ?? "", item.link ?? ""].map((p) => p.trim()).filter(Boolean).join("\n\n");
}

/**
 * The prompt Start gives an agent: `template` (the built-in one when blank)
 * with `{title}`, `{detail}`, `{link}` and `{id}` filled in, in one pass, so
 * an item that holds a placeholder is left as written. A line whose
 * placeholders are all blank is left out; a template naming none of title,
 * detail and link gets the item's words after it.
 */
export function actionPrompt(item: ActionItem, template: string): string {
  const t = template.trim() || DEFAULT_ACTION_PROMPT;
  const values: Record<string, string> = { "{title}": item.title.trim(), "{detail}": (item.detail ?? "").trim(), "{link}": (item.link ?? "").trim(), "{id}": item.id };
  const lines = t.split("\n").flatMap((line) => {
    let filled = false;
    let blank = false;
    const out = line.replace(/\{(title|detail|link|id)\}/g, (k) => {
      if (values[k]) filled = true;
      else blank = true;
      return values[k];
    });
    return blank && !filled ? [] : [out];
  });
  const text = lines.join("\n").replace(/\n{3,}/g, "\n\n").trim();
  return ITEM_PLACES.some((k) => t.includes(k)) ? text : `${text}\n\n${itemText(item)}`;
}

/** The new-session form for an action item: the prompt for an agent to do it, and where it came from. */
export function startPreset(item: ActionItem, template = ""): NewSessionPreset {
  return { prompt: actionPrompt(item, template), machine: item.source?.machine || null, path: item.source?.dir || null };
}

/** What Address the review sends: the PR's address. */
export function addressPrompt(pr: ReviewPr): string {
  return `Address the review on ${pr.url}.`;
}

/** The task as Maya's brain reads it when it picks a session: an action item's own words, or what a PR asks for. */
export function taskText(task: { kind: "action"; item: ActionItem } | { kind: "review" | "myPr"; pr: ReviewPr }): string {
  if (task.kind === "action") return itemText(task.item);
  const { pr } = task;
  return `${task.kind === "review" ? "review" : "address the review on"} ${pr.repo} #${pr.number}: ${pr.title} (${pr.url})`;
}
