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
  actionId?: string;
  pr?: ReviewPr;
  run?: DeploymentRun;
  session?: OpenTarget;
  /** The agent session an action item came from; what `openSession` reads. */
  source?: ActionSource;
}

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
  const row: TodoRow = { key: `action:${a.id}`, kind: "action", title: a.title, line, age: done ? done.at : a.createdAt, done, tickable: true, actionId: a.id };
  if (a.link) row.link = a.link;
  if (a.source) row.source = a.source;
  return row;
}

function prRow(p: ReviewPr): TodoRow | null {
  const base = { title: p.title, age: time(p.updatedAt), done: null, tickable: false, link: p.url, pr: p };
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
    tickHint: TICK_HINT.deployment,
    link: r.url,
    run: r,
  };
}

/** The rows of the To do list: open ones newest first, then those done in the last day, most recently done first. */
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
    done.push({ key: d.key, kind: d.kind, title: d.title, line: [d.line], age: d.at, done: { at: d.at, why: d.why, auto: true }, tickable: false });
  }
  open.sort((a, b) => b.age - a.age);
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

/** The new-session form for an action item: its title, detail and link as the prompt, and where it came from. */
export function startPreset(item: ActionItem): NewSessionPreset {
  const parts = [item.title, item.detail ?? "", item.link ?? ""].map((p) => p.trim()).filter(Boolean);
  return { prompt: parts.join("\n\n"), machine: item.source?.machine || null, path: item.source?.dir || null };
}

/** What Address the review sends: the PR's address. */
export function addressPrompt(pr: ReviewPr): string {
  return `Address the review on ${pr.url}.`;
}

/** The task as Maya's brain reads it when it picks a session: an action item's prompt, or what a PR asks for. */
export function taskText(task: { kind: "action"; item: ActionItem } | { kind: "review" | "myPr"; pr: ReviewPr }): string {
  if (task.kind === "action") return startPreset(task.item).prompt;
  const { pr } = task;
  return `${task.kind === "review" ? "review" : "address the review on"} ${pr.repo} #${pr.number}: ${pr.title} (${pr.url})`;
}
