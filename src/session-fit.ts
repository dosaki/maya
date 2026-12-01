import { relatedSession } from "./reviews";
import type { ActionSource, Card, CardState, ReviewPr } from "./types";

/** What My Work wants a session for. */
export type FitTask =
  | {
      kind: "action";
      source: ActionSource | null;
      link: string | null;
      /** This Maya's name, the machine a local card (one with no `machine`) runs on; unknown (the phone, or not loaded yet) lets a local card pass. */
      here?: string | null;
    }
  | { kind: "review"; pr: ReviewPr; clonesDir: string | null }
  | { kind: "myPr"; pr: ReviewPr };

export interface Fit {
  /** Every offered card: the rule's matches first in rule order, then the rest, most recently active first. */
  sessions: Card[];
  /** The first preselectable match; null when none. */
  picked: Card | null;
  /** The preselectable matches of the winning rule; more than one is a tie. */
  tied: Card[];
  /** Some rule matched. */
  matched: boolean;
}

/** What `pick_session` takes for each session; mirrors the Rust `Candidate`. */
export interface Candidate {
  id: string;
  name: string;
  folder: string;
  branch: string | null;
  pr: string | null;
  state: string;
  snippet: string;
}

const STATE_WORD: Record<CardState, string> = { idle: "idle", working: "working", awaiting: "awaiting a decision", completed: "completed" };

/** The project a folder belongs to: its last segment, outside any worktree folder. */
export function projectOf(path: string): string {
  const parts = path.replace(/\\/g, "/").split("/").filter(Boolean);
  const wt = parts.findIndex((p, i) => i > 0 && (p === ".worktrees" || (p === "worktrees" && parts[i - 1] === ".claude")));
  const base = wt === -1 ? parts : parts.slice(0, parts[wt] === "worktrees" ? wt - 1 : wt);
  return base[base.length - 1] ?? "";
}

export function sendable(card: Card): { enabled: boolean; preselect: boolean; hint: string } {
  if (card.state === "awaiting") return { enabled: false, preselect: false, hint: "Answer its question first" };
  if (card.state === "working") {
    return card.harness === "claude-code"
      ? { enabled: true, preselect: true, hint: "Gets this when it finishes its current step" }
      : { enabled: true, preselect: false, hint: "" };
  }
  return { enabled: true, preselect: true, hint: "" };
}

export function sessionLabel(card: Card): string {
  const parts = [card.name, STATE_WORD[card.state]];
  if (card.machine) parts.push(card.machine);
  if (card.pr) parts.push(`PR #${card.pr.number}`);
  return parts.join(" · ");
}

export function candidateOf(card: Card): Candidate {
  return {
    id: card.sessionId,
    name: card.name,
    folder: card.cwd,
    branch: card.branch ?? null,
    pr: card.pr?.url ?? null,
    state: card.state,
    snippet: card.snippet.slice(0, 200),
  };
}

const byRecent = (a: Card, b: Card) => b.stateSince - a.stateSince;
const isIdle = (c: Card) => c.state === "idle" || c.state === "completed";

/** A project rule's matches: idle (and completed) ones before working, each most recent first. */
function idleFirst(cards: Card[]): Card[] {
  return [...cards].sort((a, b) => Number(isIdle(b)) - Number(isIdle(a)) || byRecent(a, b));
}

/** Narrows an action item's project matches to idle sessions when there are any; a working one is second best. */
function narrow(cards: Card[], preferIdle: boolean): Card[] {
  if (!preferIdle) return cards;
  const idle = cards.filter(isIdle);
  return idle.length > 0 ? idle : cards;
}

interface Rule {
  matches: Card[];
  preferIdle: boolean;
}

function rulesFor(task: FitTask, cards: Card[]): Rule[] {
  const recent = (cs: Card[]) => [...cs].sort(byRecent);
  if (task.kind === "action") {
    const src = task.source;
    const out: Rule[] = [];
    const sameMachine = (c: Card) => !c.machine || !src?.machine || c.machine === src.machine;
    // `source.machine` is always the name of the Maya the item was added on, so a local card is this Maya's.
    const onItsMachine = (c: Card) => !src?.machine || (c.machine || task.here || src.machine) === src.machine;
    out.push({ matches: src?.session ? recent(cards.filter((c) => c.sessionId === src.session && sameMachine(c))) : [], preferIdle: false });
    out.push({ matches: task.link ? recent(cards.filter((c) => c.pr?.url === task.link)) : [], preferIdle: false });
    const project = src?.dir ? projectOf(src.dir) : "";
    out.push({ matches: project ? idleFirst(cards.filter((c) => projectOf(c.cwd) === project && onItsMachine(c))) : [], preferIdle: true });
    return out;
  }
  const repoName = task.pr.repo.split("/").pop() ?? task.pr.repo;
  const inRepo = { matches: recent(cards.filter((c) => projectOf(c.cwd) === repoName && isIdle(c))), preferIdle: false };
  if (task.kind === "review") {
    const related = relatedSession(task.pr, cards, task.clonesDir);
    return [{ matches: related ? [related] : [], preferIdle: false }, inRepo];
  }
  return [{ matches: recent(cards.filter((c) => c.pr?.url === task.pr.url)), preferIdle: false }, inRepo];
}

export function fitSessions(task: FitTask, board: Card[]): Fit {
  const cards = board.filter((c) => !c.brain);
  const rules = rulesFor(task, cards);
  const matched = rules.some((r) => r.matches.some((c) => sendable(c).preselect));
  let tied: Card[] = [];
  for (const r of rules) {
    const ok = r.matches.filter((c) => sendable(c).preselect);
    if (ok.length > 0) {
      tied = narrow(ok, r.preferIdle);
      break;
    }
  }
  const first = [...new Set(rules.flatMap((r) => r.matches))];
  const rest = cards.filter((c) => !first.includes(c)).sort(byRecent);
  return { sessions: [...first, ...rest], picked: tied[0] ?? null, tied, matched };
}

export function needsCheck(fit: Fit): boolean {
  return fit.tied.length > 1 || (!fit.matched && fit.sessions.some((c) => sendable(c).preselect));
}
