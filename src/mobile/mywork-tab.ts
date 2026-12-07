// The phone's My Work tab: when it shows, what its strip counts, and what
// opening a row's session does where there is no Resume-at.

import { buildTodo, type OpenTarget } from "../mywork-model";
import type { Card, WorkView } from "../types";
import type { NetworkStatus } from "./network";
import type { WorkColumn } from "./strip";

/** What `pending_tap` hands back for a tapped action item's notification (`alerts::MY_WORK_TAP`). */
export const MY_WORK_TAP = "maya:my-work";

export const RESUME_FROM_SESSIONS = "Resume it with Resume, under To do";

/** My Work is the main's list: the tab shows while the phone is joined to one. */
export function myWorkTabShown(s: NetworkStatus): boolean {
  return s.role === "assistant";
}

/**
 * The tab that shows the sessions: My Work (To do and the board's columns)
 * while joined to a main that shares them, so Sessions hides; Sessions
 * otherwise, which then holds the Join card or says why the main shares none.
 */
export function homeTab(s: NetworkStatus): "mywork" | "sessions" {
  const m = s.assistant.mirror;
  return myWorkTabShown(s) && m !== "refused" && m !== "unsupported" ? "mywork" : "sessions";
}

/** The strip's counts: the open To do rows, and the board's cards in each state. */
export function workCounts(view: WorkView | null, board: Card[], now: number): Record<WorkColumn, number> {
  const todo = view && !view.mainTooOld ? buildTodo(view, board, now).filter((r) => !r.done).length : 0;
  const working = board.filter((c) => c.state === "working").length;
  const idle = board.filter((c) => c.state === "idle").length;
  return { todo, working, idle, awaiting: board.filter((c) => c.state === "awaiting").length, completed: board.filter((c) => c.state === "completed").length };
}

/** Opens a row's session: a running one's card, as tapping a card does; a closed one is resumed with Resume. */
export function openWorkTarget(t: OpenTarget, cards: Card[], open: (card: Card) => void, toast: (text: string) => void): void {
  if (t.kind === "card") {
    open(cards.find((c) => c.sessionId === t.card.sessionId) ?? t.card);
    return;
  }
  toast(RESUME_FROM_SESSIONS);
}
