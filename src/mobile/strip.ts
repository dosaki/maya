// The phone's column strip: which of the four columns are on screen, how
// many fit the width, and where the board scrolls to show one.

import { COLUMNS, type Card, type CardState } from "../types";

/** The gap between columns and the gutter either side, in CSS pixels (dp). */
export const GAP = 12;
export const SIDE = 12;
/** A column narrower than this is unreadable. */
export const MIN_COLUMN = 200;

/** How many columns fit: as many of at least 200 dp as the width takes, one to four. */
export function columnsFor(width: number): number {
  const usable = width - 2 * SIDE;
  for (let n = 4; n > 1; n--) {
    if (n * MIN_COLUMN + (n - 1) * GAP <= usable) return n;
  }
  return 1;
}

export function columnWidth(width: number, n: number): number {
  return (width - 2 * SIDE - (n - 1) * GAP) / n;
}

/** The leftmost column on screen, from the board's scroll position. */
export function activeColumn(scrollLeft: number, colWidth: number): number {
  return Math.max(0, Math.min(COLUMNS.length - 1, Math.round(scrollLeft / (colWidth + GAP))));
}

export function scrollLeftFor(index: number, colWidth: number): number {
  return index * (colWidth + GAP);
}

/** The indices on screen when `active` is the leftmost and `n` fit, kept inside the four. */
export function visibleColumns(active: number, n: number): number[] {
  const first = Math.max(0, Math.min(active, COLUMNS.length - n));
  return Array.from({ length: Math.min(n, COLUMNS.length) }, (_, i) => first + i);
}

/** Awaiting Decision when something waits, else Working. */
export function openingColumn(cards: Card[]): number {
  const wanted: CardState = cards.some((c) => c.state === "awaiting") ? "awaiting" : "working";
  return COLUMNS.findIndex((c) => c.state === wanted);
}

export function renderStrip(counts: Record<CardState, number>, visible: number[], onPick: (index: number) => void): HTMLElement {
  const nav = document.createElement("nav");
  nav.className = "strip";
  nav.setAttribute("aria-label", "Columns");
  COLUMNS.forEach((col, i) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = `strip__tab strip__tab--${col.state}`;
    b.dataset.column = col.state;
    b.setAttribute("aria-pressed", String(visible.includes(i)));
    const name = document.createElement("span");
    name.className = "strip__name";
    name.textContent = col.title;
    const count = document.createElement("span");
    count.className = "strip__count";
    count.textContent = String(counts[col.state]);
    b.append(name, count);
    b.addEventListener("click", () => onPick(i));
    nav.append(b);
  });
  return nav;
}

/** The My Work tab's columns, in the strip's order: To do, then the board's, as the desktop has them. */
export type WorkColumn = "todo" | "working" | "awaiting" | "idle" | "completed";
export const WORK_COLUMNS: { column: WorkColumn; title: string }[] = [
  { column: "todo", title: "To do" },
  { column: "idle", title: "Idle" },
  { column: "working", title: "Working" },
  { column: "awaiting", title: "Awaiting" },
  { column: "completed", title: "Completed" },
];

/**
 * The My Work strip: one button per column with its count, the shown one
 * pressed. Clicks are heard by `wireWorkStrip` on the host, so a repaint
 * may patch these buttons in place.
 */
export function renderWorkStrip(counts: Record<WorkColumn, number>, active: WorkColumn): HTMLElement {
  const nav = document.createElement("nav");
  nav.className = "strip strip--work";
  nav.setAttribute("aria-label", "Columns");
  for (const { column, title } of WORK_COLUMNS) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = `strip__tab strip__tab--${column}`;
    b.dataset.workColumn = column;
    b.setAttribute("aria-pressed", String(column === active));
    const name = document.createElement("span");
    name.className = "strip__name";
    name.textContent = title;
    const count = document.createElement("span");
    count.className = "strip__count";
    count.textContent = String(counts[column]);
    b.append(name, count);
    nav.append(b);
  }
  return nav;
}

/** Hears the My Work strip's buttons in `host`, once. */
export function wireWorkStrip(host: HTMLElement, onPick: (column: WorkColumn) => void): void {
  host.addEventListener("click", (ev) => {
    const b = (ev.target as Element).closest<HTMLElement>("[data-work-column]");
    const column = WORK_COLUMNS.find((c) => c.column === b?.dataset.workColumn)?.column;
    if (column) onPick(column);
  });
}
