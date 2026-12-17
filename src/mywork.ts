// The My Work tab: one to-do list (action items, reviews, the user's PRs
// with an answer, deployments waiting on them) beside the board's Awaiting
// decision and Completed cards. The rows come from `mywork-model.ts`; this
// file paints them and turns clicks into commands.
//
// Repaints patch the page in place (`morph`), so every listener is
// delegated from the pane, and what the user is typing lives in the inputs
// a repaint keeps. Agent-written text is only ever set as text.

import { wireCards, type CardDeps } from "./board";
import { renderCard } from "./card";
import { formatAge } from "./format";
import { iconButton, iconElement } from "./icons";
import { morph } from "./morph";
import { addressPrompt, buildTodo, startPreset, taskText, TODO_TYPE, settled, withOverlay, type OpenTarget, type Overlay, type TodoRow } from "./mywork-model";
import { dueLabel, fromInputValue, snoozeChoices, toInputValue } from "./due";
import { pending, pendingName } from "./pending";
import type { NewSessionPreset, SendTo } from "./newsession";
import { matchesSearch, matchesTodo } from "./search";
import { candidateOf, fitSessions, needsCheck, sendable, type Candidate, type FitTask } from "./session-fit";
import type { ActionItem, Card, CardState, ReviewPr, WorkView } from "./types";

export interface MyWorkDeps {
  /** A Tauri command; every change to the list goes through one. */
  invoke(cmd: string, args?: Record<string, unknown>): Promise<unknown>;
  toast(text: string): void;
  /** Review a PR as the Pull Requests tab's Review button does; settles when the review has started or failed. */
  review(pr: ReviewPr): Promise<unknown>;
  /**
   * Whether this Maya can review `pr` itself: a desktop assistant reviews
   * only a PR on its own list. Always, when not given.
   */
  canReview?(pr: ReviewPr): boolean;
  /** Open the new-session form filled in from an action item. */
  startFor(preset: NewSessionPreset): void;
  /** The Start prompt from Settings ("" for the built-in one). The built-in one, when not given (the phone). */
  actionPrompt?(): string;
  /** Open a row's session: its card's window, or a closed session's way back. */
  openSession(target: OpenTarget): void;
  /** The folders the add row's More offers (the New session dialog's). */
  listDirs(): Promise<string[]>;
  /** The Awaiting decision and Completed cards behave as on the Sessions board. */
  cards: CardDeps;
  /** Which question of a card's ask to show, as the board does. */
  nextFor?(card: Card): number;
  /** Where Maya clones a PR to review it; what tells a review session by its folder. */
  clonesDir?: () => string | null;
  /**
   * Maya's brain picks one of `candidates` for `task`, with a reason; null
   * for none or no answer. Without it (the phone) the rules alone decide.
   */
  pickSession?(task: string, candidates: Candidate[]): Promise<{ session: string; why: string } | null>;
  /**
   * The configured review prompt for `pr`, for a session that has not
   * checked it out. Without it (the phone) Review starts a review session
   * at once, as the Pull Requests tab's does.
   */
  reviewPrompt?(pr: ReviewPr): Promise<string>;
}

/** One of the page's columns: To do, and the board's four. */
export type MyWorkColumn = "todo" | "working" | "awaiting" | "idle" | "completed";

/**
 * How the page is laid out: the desktop's To do beside a pair of the
 * board's columns (Working and Awaiting decision, or Idle and Completed,
 * picked by two tabs; all four on a wide window), or
 * the phone's one column at a time (chosen by its strip), with each row's
 * buttons under its text and no folder in the add row's More.
 */
export interface MyWorkOptions {
  layout?: "desktop" | "phone";
  /** The search box's words: To do and the session columns show only what matches. */
  query?: string;
  /** The phone's shown column; To do when not said. */
  column?: MyWorkColumn;
}

/** How long the To do list stays held after the pointer leaves it. */
export const HOLD_MS = 1000;

export const TOO_OLD = "Your main Maya is too old for My Work.";
export const ON_THE_MAIN = "Answer it on the main";
/** What a change says when it waits on an assistant for its main. */
export const QUEUED = "Saved; it shows when the main Maya is back.";
/**
 * How long an answered tick, reopen or delete keeps showing when no list
 * shows it yet (the phone's, or an assistant's, comes after the answer).
 */
export const OVERLAY_HOLD_MS = 5_000;
/** The add line's spinner name. */
const ADD_NAME = "work-add";

/** Why Review is off on an assistant whose own forge list lacks the PR. */
export function connectToReview(pr: ReviewPr): string {
  return `Connect ${FORGE_LABEL[pr.forge]} on this Maya to review here`;
}

/** What the page remembers between repaints. */
interface Ui {
  /** The action item whose Edit form is open. */
  editing: string | null;
  /** The add row's More fields show. */
  more: boolean;
  /** The More folder list, once fetched. */
  dirs: string[] | null;
  /** Rows (or "add") with a command in flight: their buttons wait. */
  busy: Set<string>;
  /** The desktop's pair of card columns: Working and Awaiting decision, or Idle and Completed. */
  pair: Pair;
  /**
   * Rows the user just added, until the list has them: each goes to its
   * place at once even while the list is held, since the add box is in it.
   */
  placed: Set<string>;
  /** Action items shown done, open or deleted until their command answers, by id. */
  overlay: Overlay;
  /** Overlay entries whose command has answered: each ends when a list shows it, or at its timer. */
  overlayHolds: Map<string, ReturnType<typeof setTimeout>>;
}

type Pair = "active" | "rest";
const PAIRS: Record<Pair, { name: string; columns: [CardState, string][] }> = {
  active: { name: "Working · Awaiting decision", columns: [["working", "Working"], ["awaiting", "Awaiting decision"]] },
  rest: { name: "Idle · Completed", columns: [["idle", "Idle"], ["completed", "Completed"]] },
};
/** The four columns in the Sessions board's order; each pair keeps its own order within it. */
const LANES: [CardState, string][] = [["idle", "Idle"], ["working", "Working"], ["awaiting", "Awaiting decision"], ["completed", "Completed"]];

/**
 * The To do list held still while the pointer is over it: the rows keep
 * `order`, and a row that went away is drawn from `last`, greyed.
 */
interface Hold {
  order: string[];
  /** Each held row as last drawn. */
  last: Map<string, TodoRow>;
  /** Ends the hold, once the pointer has left. */
  timer: ReturnType<typeof setTimeout> | null;
}

/** A row as the list draws it: `gone` when it went away while the list was held. */
interface Shown {
  row: TodoRow;
  gone: boolean;
}

interface Page {
  view: WorkView | null;
  board: Card[];
  now: number;
  deps: MyWorkDeps;
  opts: MyWorkOptions;
  /** The live rows, in the list's own order; what a click acts on. */
  rows: TodoRow[];
  /** The rows as drawn: `rows`, or in the held order while held. */
  shown: Shown[];
  hold: Hold | null;
  ui: Ui;
}

const pages = new WeakMap<HTMLElement, Page>();

const FORGE_LABEL = { github: "GitHub", gitlab: "GitLab" } as const;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
}

function action(b: HTMLElement, name: string): HTMLElement {
  b.dataset.action = name;
  return b;
}

function textButton(className: string, name: string, text: string): HTMLButtonElement {
  const b = el("button", className, text);
  b.type = "button";
  b.dataset.action = name;
  return b;
}

/** `b` named for its spinner: `work-<button>:<row key>`, the button being its action less `todo-`. */
function waits<T extends HTMLElement>(b: T, key: string): T {
  b.dataset.pending = `work-${b.dataset.action!.replace(/^todo-/, "")}:${key}`;
  return b;
}

/** A blank field is no value. */
function given(v: string | undefined): string | null {
  return v && v.trim() ? v.trim() : null;
}

/**
 * Paints the My Work page into `root` (its pane), patching what is already
 * there. Call it again whenever the list, the cards or the clock move on.
 */
export function renderMyWork(root: HTMLElement, view: WorkView | null, board: Card[], now: number, deps: MyWorkDeps, opts: MyWorkOptions = {}): void {
  let page = pages.get(root);
  if (!page) {
    page = { view, board, now, deps, opts, rows: [], shown: [], hold: null, ui: { editing: null, more: false, dirs: null, busy: new Set(), pair: "active", placed: new Set(), overlay: new Map(), overlayHolds: new Map() } };
    pages.set(root, page);
    wire(root, page);
  }
  Object.assign(page, { view, board, now, deps, opts });
  if (view) for (const id of [...page.ui.overlayHolds.keys()]) if (settled(view, id, page.ui.overlay.get(id)!)) dropOverlay(page, id);
  paint(root, page);
}

function phone(page: Page): boolean {
  return page.opts.layout === "phone";
}

function paint(root: HTMLElement, page: Page): void {
  page.rows = page.view && !page.view.mainTooOld ? buildTodo(withOverlay(page.view, page.ui.overlay, page.now), page.board, page.now) : [];
  // The phone's other columns take the To do list off screen: nothing to hold.
  if (phone(page) && (page.opts.column ?? "todo") !== "todo") endHold(page);
  page.shown = held(page);
  const fresh = el("div", phone(page) ? "mywork mywork--phone" : "mywork");
  const columns: Record<MyWorkColumn, () => HTMLElement> = {
    todo: () => renderTodo(page),
    working: () => cardColumn(page, "working", "Working"),
    awaiting: () => cardColumn(page, "awaiting", "Awaiting decision"),
    idle: () => cardColumn(page, "idle", "Idle"),
    completed: () => cardColumn(page, "completed", "Completed"),
  };
  if (phone(page)) fresh.append(columns[page.opts.column ?? "todo"]());
  else fresh.append(renderTodo(page), pairColumns(page));
  const old = root.querySelector(":scope > .mywork");
  if (old) morph(old, fresh);
  else root.append(fresh);
  pending.apply(root);
}

/**
 * The rows in the held order: kept rows first (a vanished one greyed), then
 * new ones; but a row the user just added goes to its own place.
 */
function held(page: Page): Shown[] {
  const { hold, rows } = page;
  const live = new Map(rows.map((r) => [r.key, r]));
  const arrived = [...page.ui.placed].filter((k) => live.has(k));
  for (const k of arrived) page.ui.placed.delete(k);
  if (!hold) return rows.map((row) => ({ row, gone: false }));
  for (const r of rows) if (!hold.last.has(r.key)) hold.order.push(r.key);
  for (const key of arrived) place(hold, rows, key);
  const shown: Shown[] = [];
  for (const key of hold.order) {
    const r = live.get(key);
    if (r) hold.last.set(key, r);
    const row = r ?? hold.last.get(key);
    if (row) shown.push({ row, gone: !r });
  }
  return shown;
}

/** Moves `key` in the held order to just before the next row the live order puts after it. */
function place(hold: Hold, rows: TodoRow[], key: string): void {
  hold.order.splice(hold.order.indexOf(key), 1);
  const after = rows.slice(rows.findIndex((r) => r.key === key) + 1).find((r) => hold.order.includes(r.key));
  if (after) hold.order.splice(hold.order.indexOf(after.key), 0, key);
  else hold.order.push(key);
}

/** The pointer is over the To do list (or a finger on it): hold it, or keep holding it. */
function startHold(page: Page): void {
  if (page.hold) {
    if (page.hold.timer !== null) clearTimeout(page.hold.timer);
    page.hold.timer = null;
    return;
  }
  page.hold = { order: page.shown.map((s) => s.row.key), last: new Map(page.shown.map((s) => [s.row.key, s.row])), timer: null };
}

/** The pointer left the To do list: it sorts itself `HOLD_MS` later. */
function releaseHold(root: HTMLElement, page: Page): void {
  const hold = page.hold;
  if (!hold) return;
  if (hold.timer !== null) clearTimeout(hold.timer);
  hold.timer = setTimeout(() => {
    hold.timer = null;
    if (page.hold !== hold) return;
    page.hold = null;
    paint(root, page);
  }, HOLD_MS);
}

function endHold(page: Page): void {
  if (page.hold?.timer != null) clearTimeout(page.hold.timer);
  page.hold = null;
}

function head(title: string, count: string): HTMLElement {
  const h = el("header", "column__head");
  h.append(el("h2", "column__title", title), el("span", "column__count", count));
  return h;
}

function query(page: Page): string {
  return page.opts.query?.trim() ?? "";
}

/** The board's cards the search leaves. */
function searched(page: Page): Card[] {
  const q = query(page);
  return q ? page.board.filter((c) => matchesSearch(c, q)) : page.board;
}

/**
 * The To do rows to draw: the held order, less what the search hides. The
 * hold keeps every row, so clearing the search puts each back in place.
 */
function visible(page: Page): Shown[] {
  const q = query(page);
  return q ? page.shown.filter((s) => matchesTodo(s.row, q)) : page.shown;
}

/** For the search box's "3 of 12": the rows and cards shown, of all of them. */
export function myWorkCount(root: HTMLElement): { shown: number; total: number } | null {
  const page = pages.get(root);
  if (!page) return null;
  const rows = visible(page).filter((s) => !s.gone).length;
  return { shown: rows + searched(page).length, total: page.rows.length + page.board.length };
}

/** The board's cards in one state, in the board's order, drawn as the board draws them. */
function cardColumn(page: Page, state: CardState, title: string): HTMLElement {
  const cards = searched(page).filter((c) => c.state === state).sort((a, b) => b.stateSince - a.stateSince);
  const col = el("section", `column column--${state}`);
  col.dataset.state = state;
  const list = el("div", "column__cards");
  if (cards.length === 0) list.append(el("div", "column__empty", query(page) ? "No matches" : "Nothing here"));
  for (const c of cards) list.append(renderCard(c, page.now, page.deps.nextFor?.(c) ?? 0));
  col.append(head(title, String(cards.length)), list);
  return col;
}

/**
 * The two tabs and the board's four columns, in the board's order. A
 * narrow window shows the chosen tab's pair (styles.css hides the other by
 * `data-pair`); a wide one shows all four and no tabs.
 */
function pairColumns(page: Page): HTMLElement {
  const box = el("section", "mywork__pair");
  box.dataset.pair = page.ui.pair;
  const tabs = el("div", "mywork__tabs");
  tabs.setAttribute("role", "group");
  tabs.setAttribute("aria-label", "Sessions");
  for (const pair of ["active", "rest"] as const) {
    const { name, columns } = PAIRS[pair];
    const b = el("button", `mywork__tab mywork__tab--${pair}`);
    b.type = "button";
    b.dataset.action = "work-pair";
    b.dataset.pair = pair;
    b.setAttribute("aria-pressed", String(page.ui.pair === pair));
    const count = searched(page).filter((c) => columns.some(([state]) => state === c.state)).length;
    b.append(el("span", "mywork__tab-name", name), el("span", "mywork__tab-count", String(count)));
    tabs.append(b);
  }
  const cols = el("div", "mywork__cols");
  // Keyed by state, so a repaint keeps each column's own node (and its scroll).
  cols.append(
    ...LANES.map(([state, title]) => {
      const col = cardColumn(page, state, title);
      col.dataset.key = `column:${state}`;
      return col;
    }),
  );
  box.append(tabs, cols);
  return box;
}

/** The Idle column's + and Resume, under the To do heading. */
function sessionsRow(): HTMLElement {
  const row = el("div", "todo__sessions");
  const add = textButton("column__add", "new-session", "+");
  add.title = "New session";
  add.setAttribute("aria-label", "New session");
  const resume = textButton("column__add", "resume-session", "");
  resume.title = "Resume a past session";
  resume.setAttribute("aria-label", "Resume a past session");
  resume.append(iconElement("resume", 12));
  row.append(el("span", "todo__label", "Sessions"), add, resume);
  return row;
}

function renderTodo(page: Page): HTMLElement {
  const { view, rows, ui } = page;
  const col = el("section", "column column--todo");
  const listed = view && !view.mainTooOld;
  const shown = visible(page);
  const open = query(page) ? shown.filter((s) => !s.gone && !s.row.done).length : rows.filter((r) => !r.done).length;
  col.append(head("To do", listed ? String(open) : ""), sessionsRow());
  const scroll = el("div", "todo__scroll");
  col.append(scroll);
  if (!view) {
    scroll.append(el("div", "column__empty", "Loading…"));
    return col;
  }
  if (view.mainTooOld) {
    scroll.append(el("div", "column__empty todo__too-old", TOO_OLD));
    return col;
  }
  if (view.notice) scroll.append(el("div", "todo__notice", view.notice));
  for (const e of view.snapshot.errors) scroll.append(el("div", "reviews__error", e.message));
  const list = el("div", "todo");
  list.append(addRow(ui, phone(page)));
  if (ui.more) list.append(moreFields(ui, phone(page)));
  for (const { row, gone } of shown) list.append(gone ? goneRow(row, page.now) : renderRow(row, page));
  scroll.append(list);
  if (query(page) && shown.length === 0) scroll.append(el("div", "column__empty", "No matches"));
  return col;
}

function addRow(ui: Ui, onPhone: boolean): HTMLElement {
  const row = el("div", "todo__add");
  row.dataset.row = "add";
  const plus = el("span", "todo__plus", "+");
  plus.setAttribute("aria-hidden", "true");
  const input = el("input", "todo__input");
  input.type = "text";
  input.name = "title";
  input.placeholder = "Add an action item";
  input.setAttribute("aria-label", "New action item");
  input.disabled = ui.busy.has("add");
  const more = action(iconButton("more", onPhone ? "More: detail, link" : "More: detail, link, folder", "todo__btn todo__btn--quiet"), "todo-more");
  more.setAttribute("aria-expanded", String(ui.more));
  row.append(plus, input, more);
  return row;
}

/** The add row's More: a detail, a link, and (not on the phone, which has no folders to pick) the folder the item is about. */
function moreFields(ui: Ui, onPhone: boolean): HTMLElement {
  const box = el("div", "todo__more");
  const detail = el("textarea", "todo__field");
  detail.name = "detail";
  detail.rows = 2;
  detail.placeholder = "Detail";
  detail.setAttribute("aria-label", "Detail");
  const link = el("input", "todo__field");
  link.type = "url";
  link.name = "link";
  link.placeholder = "Link (https://…)";
  link.setAttribute("aria-label", "Link");
  const bar = el("div", "todo__bar");
  if (onPhone) bar.append(el("span", "todo__spacer"));
  else bar.append(folderPicker(ui));
  const add = textButton("card__btn card__btn--primary", "todo-add", "Add");
  add.dataset.pending = ADD_NAME;
  add.disabled = ui.busy.has("add");
  bar.append(add);
  box.append(detail, link, bar);
  return box;
}

function folderPicker(ui: Ui): HTMLSelectElement {
  const dir = el("select", "todo__field");
  dir.name = "dir";
  dir.setAttribute("aria-label", "Folder");
  const none = el("option", "", ui.dirs === null ? "Loading folders…" : "No folder");
  none.value = "";
  dir.append(none);
  for (const d of ui.dirs ?? []) {
    const o = el("option", "", d);
    o.value = d;
    dir.append(o);
  }
  return dir;
}

function tick(r: TodoRow, now: number): HTMLElement {
  if (r.done) {
    const ago = `Done ${formatAge(r.done.at, now)} ago`;
    if (r.tickable && r.actionId) {
      const b = waits(textButton("tick tick--done", "todo-reopen", ""), r.key);
      b.setAttribute("aria-pressed", "true");
      b.setAttribute("aria-label", `Done: ${r.title}. Press to bring it back`);
      b.title = `${ago} · click to bring it back`;
      b.append(iconElement("tick", 12));
      return b;
    }
    const s = el("span", "tick tick--done tick--auto");
    s.setAttribute("role", "img");
    s.setAttribute("aria-label", r.done.why ? `Done: ${r.done.why}` : "Done");
    s.title = r.done.why ? `${ago}: ${r.done.why}` : ago;
    s.append(iconElement("tick", 12));
    return s;
  }
  if (r.tickable && r.actionId) {
    const b = waits(textButton("tick", "todo-done", ""), r.key);
    b.setAttribute("aria-label", `Done: ${r.title}`);
    b.title = "Done";
    b.append(iconElement("tick", 12));
    return b;
  }
  const s = el("span", "tick tick--auto");
  s.setAttribute("role", "img");
  if (r.tickHint) {
    s.title = r.tickHint;
    s.setAttribute("aria-label", r.tickHint);
  }
  return s;
}

/** The coloured type, with a green or red dot on Your PR. */
function typeLabel(r: TodoRow): HTMLElement {
  const t = el("span", `todo__type todo__type--${r.kind}`);
  if (r.kind === "myPr" && r.review) {
    const pip = el("span", `todo__pip todo__pip--${r.review}`);
    pip.setAttribute("aria-hidden", "true");
    t.append(pip, `${TODO_TYPE.myPr} · ${r.review === "approved" ? "approved" : "changes requested"}`);
  } else {
    t.textContent = TODO_TYPE[r.kind];
  }
  return t;
}

function meta(r: TodoRow, now: number): HTMLElement {
  const m = el("div", "todo__meta");
  m.append(typeLabel(r));
  r.line.forEach((part, i) => {
    if (r.kind === "action" && i === 0) m.append(el("span", "todo__from", part));
    else if (r.kind === "action" && i === 1 && r.link) {
      // Not a real link: a click opens it in the browser, never in Maya's window.
      const link = el("span", "todo__link", part);
      link.dataset.action = "todo-link";
      waits(link, r.key);
      link.setAttribute("role", "link");
      link.tabIndex = 0;
      link.title = r.link;
      m.append(link);
    } else m.append(el("span", "", part));
  });
  if (r.due != null && !r.done) m.append(el("span", `todo__due${r.isDue ? " todo__due--now" : ""}`, `due ${dueLabel(r.due, now)}`));
  if (r.done) {
    if (r.done.why) m.append(el("span", "", r.done.why));
    m.append(el("span", "todo__age", `done ${formatAge(r.done.at, now)} ago`));
  } else {
    m.append(el("span", "todo__age", formatAge(r.age, now)));
  }
  return m;
}

function buttons(r: TodoRow, page: Page): HTMLElement {
  const acts = el("div", "todo__acts");
  const busy = page.ui.busy.has(r.key);
  const add = (b: HTMLButtonElement) => {
    b.disabled ||= busy;
    acts.append(b);
  };
  const open = () => add(action(iconButton("reply", "Open session", "todo__btn"), "todo-open") as HTMLButtonElement);
  const forge = (pr: ReviewPr) => add(waits(action(iconButton(pr.forge, `Open on ${FORGE_LABEL[pr.forge]}`, "todo__btn todo__btn--quiet"), "todo-forge"), r.key) as HTMLButtonElement);
  if (r.kind === "action") {
    if (r.isDue) {
      acts.append(el("span", "todo__snooze-label", "Snooze"));
      for (const c of snoozeChoices(page.now)) {
        const b = waits(textButton("card__btn card__btn--quiet todo__snooze", "todo-snooze", c.label), r.key);
        b.dataset.snooze = c.key;
        add(b);
      }
    }
    if (!r.done) add(action(iconButton("play", "Start a session for this", "todo__btn"), "todo-start") as HTMLButtonElement);
    if (r.session) open();
    add(action(iconButton("edit", "Edit", "todo__btn todo__btn--quiet"), "todo-edit") as HTMLButtonElement);
  } else if (r.kind === "review" && r.pr) {
    const review = waits(action(iconButton("search", "Review", "todo__btn todo__btn--primary"), "todo-review"), r.key) as HTMLButtonElement;
    if (page.deps.canReview && !page.deps.canReview(r.pr)) {
      review.disabled = true;
      review.title = connectToReview(r.pr);
    }
    add(review);
    forge(r.pr);
  } else if (r.kind === "myPr" && r.pr) {
    if (r.review === "changesRequested") add(action(iconButton("play", "Address the review", "todo__btn"), "todo-address") as HTMLButtonElement);
    if (r.session) open();
    forge(r.pr);
  } else if (r.kind === "deployment" && r.run?.wait.kind === "approval") {
    const can = page.view?.canAnswerDeployments ?? false;
    for (const [icon, label, cls, name] of [["check-circle", "Approve", "todo__btn--primary", "todo-approve"], ["x-circle", "Reject", "todo__btn--no", "todo-reject"]] as const) {
      const b = waits(action(iconButton(icon, label, `todo__btn ${cls}`), name), r.key) as HTMLButtonElement;
      if (!can) {
        b.disabled = true;
        b.title = ON_THE_MAIN;
      }
      add(b);
    }
  }
  return acts;
}

/** Edit an action item in place: title, detail, link, and Delete. */
function editForm(item: ActionItem, key: string, busy: boolean): HTMLElement {
  const form = el("form", "todo__edit");
  const title = el("input", "todo__field todo__field--title");
  title.type = "text";
  title.name = "title";
  title.value = item.title;
  title.setAttribute("aria-label", "Title");
  const detail = el("textarea", "todo__field");
  detail.name = "detail";
  detail.rows = 3;
  detail.value = item.detail ?? "";
  detail.placeholder = "Detail";
  detail.setAttribute("aria-label", "Detail");
  const link = el("input", "todo__field");
  link.type = "url";
  link.name = "link";
  link.value = item.link ?? "";
  link.placeholder = "Link (https://…)";
  link.setAttribute("aria-label", "Link");
  const due = el("input", "todo__field todo-due-input");
  due.type = "datetime-local";
  due.name = "due";
  due.value = item.due != null ? toInputValue(item.due) : "";
  due.setAttribute("aria-label", "Due (empty for none)");
  const bar = el("div", "todo__bar");
  const del = waits(textButton("card__btn card__btn--quiet todo__delete", "todo-delete", "Delete"), key);
  const cancel = textButton("card__btn", "todo-cancel", "Cancel");
  const save = waits(textButton("card__btn card__btn--primary", "todo-save", "Save"), key);
  for (const b of [del, cancel, save]) b.disabled = busy;
  bar.append(del, el("span", "todo__spacer"), cancel, save);
  form.append(title, detail, link, due, bar);
  return form;
}

function renderRow(r: TodoRow, page: Page): HTMLElement {
  const row = el("div", `todo__row todo__row--${r.kind}${r.done ? " todo__row--done" : ""}`);
  row.dataset.row = r.key;
  if (r.isDue) row.classList.add("is-due");
  const t = tick(r, page.now);
  if (t instanceof HTMLButtonElement) t.disabled = page.ui.busy.has(r.key);
  row.append(t);
  const item = r.actionId && page.ui.editing === r.actionId && !r.done ? page.view?.snapshot.actions.find((a) => a.id === r.actionId) : undefined;
  if (item) {
    row.classList.add("todo__row--editing");
    row.append(editForm(item, r.key, page.ui.busy.has(r.key)));
    return row;
  }
  const body = el("div", "todo__body");
  body.append(el("span", "todo__title", r.title), meta(r, page.now));
  row.append(body);
  if (!r.done) row.append(buttons(r, page));
  return row;
}

/** A row that went away while the list was held: greyed, with nothing to press. */
function goneRow(r: TodoRow, now: number): HTMLElement {
  const row = el("div", `todo__row todo__row--${r.kind} todo__row--gone${r.done ? " todo__row--done" : ""}`);
  row.dataset.row = r.key;
  row.setAttribute("aria-disabled", "true");
  const t = el("span", `tick tick--auto${r.done ? " tick--done" : ""}`);
  t.setAttribute("aria-hidden", "true");
  if (r.done) t.append(iconElement("tick", 12));
  const body = el("div", "todo__body");
  body.append(el("span", "todo__title", r.title), meta(r, now));
  for (const a of body.querySelectorAll<HTMLElement>("[data-action]")) {
    a.removeAttribute("data-action");
    a.removeAttribute("data-pending");
    a.removeAttribute("role");
    a.removeAttribute("tabindex");
  }
  row.append(t, body);
  return row;
}

function dropOverlay(page: Page, id: string): void {
  const timer = page.ui.overlayHolds.get(id);
  if (timer !== undefined) clearTimeout(timer);
  page.ui.overlayHolds.delete(id);
  page.ui.overlay.delete(id);
}

/** Keeps an answered overlay entry until a list shows it (see `renderMyWork`), or `OVERLAY_HOLD_MS`. */
function holdOverlay(root: HTMLElement, page: Page, id: string): void {
  page.ui.overlayHolds.set(
    id,
    setTimeout(() => {
      page.ui.overlayHolds.delete(id);
      page.ui.overlay.delete(id);
      paint(root, page);
    }, OVERLAY_HOLD_MS),
  );
}

/** What `run` does besides the command: an action item shown changed until it answers, and what to do once it has. */
interface RunWith {
  overlay?: [id: string, mark: "done" | "open" | "deleted"];
  onDone?: (item: unknown) => void;
}

/**
 * Runs a command for `key` under the spinner `name`, holding the row's
 * buttons until it answers, and showing its `overlay` until a list shows
 * the change (or `OVERLAY_HOLD_MS`); a refusal is shown and its overlay
 * dropped, and so is a change a desktop assistant queued (it answers no
 * item) until its main is back. False when it failed or was not run.
 */
async function run(root: HTMLElement, page: Page, key: string, name: string | undefined, cmd: string, args: Record<string, unknown>, { overlay, onDone }: RunWith = {}): Promise<boolean> {
  if (page.ui.busy.has(key) || (name !== undefined && pending.running(name))) return false;
  page.ui.busy.add(key);
  if (overlay) {
    dropOverlay(page, overlay[0]);
    page.ui.overlay.set(...overlay);
  }
  paint(root, page);
  let hold = false;
  try {
    const answer = await pending.run(name, () => page.deps.invoke(cmd, args).then((item) => ({ item })));
    if (!answer) return false;
    // The phone's commands answer nothing either way; the main shows its change.
    if (answer.item == null && cmd !== "work_deployment" && page.view?.role === "assistant" && !phone(page)) page.deps.toast(QUEUED);
    else hold = true;
    onDone?.(answer.item);
    return true;
  } catch (e) {
    page.deps.toast(String(e));
    return false;
  } finally {
    page.ui.busy.delete(key);
    if (overlay) {
      if (hold && !(page.view && settled(page.view, ...overlay))) holdOverlay(root, page, overlay[0]);
      else dropOverlay(page, overlay[0]);
    }
    paint(root, page);
  }
}

function field(scope: Element | null, name: string): string | undefined {
  return scope?.querySelector<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>(`[name=${name}]`)?.value;
}

async function addItem(root: HTMLElement, page: Page): Promise<void> {
  const input = root.querySelector<HTMLInputElement>(".todo__input");
  const title = given(input?.value);
  if (!input || !title) return;
  const more = page.ui.more ? root.querySelector(".todo__more") : null;
  const fields = { title, detail: given(field(more, "detail")), link: given(field(more, "link")) };
  const args = phone(page) ? fields : { ...fields, dir: given(field(more, "dir")) };
  const added = (item: unknown) => {
    const id = (item as { id?: unknown } | null)?.id;
    if (typeof id === "string") page.ui.placed.add(`action:${id}`);
  };
  if (!(await run(root, page, "add", ADD_NAME, "work_add", args, { onDone: added }))) return;
  input.value = "";
  for (const f of more?.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea") ?? []) f.value = "";
  page.ui.more = false;
  paint(root, page);
  root.querySelector<HTMLInputElement>(".todo__input")?.focus();
}

async function saveEdit(root: HTMLElement, page: Page, r: TodoRow, form: Element): Promise<void> {
  const typed = field(form, "due") ?? "";
  // The box shows minutes; an untouched one keeps the stored time, seconds and all, so the reminder is not fired again.
  const stored = page.view?.snapshot.actions.find((a) => a.id === r.actionId)?.due ?? null;
  const due = stored != null && typed === toInputValue(stored) ? stored : fromInputValue(typed);
  const args = { id: r.actionId, title: field(form, "title")?.trim() ?? "", detail: given(field(form, "detail")), link: given(field(form, "link")), due };
  if (await run(root, page, r.key, `work-save:${r.key}`, "work_edit", args)) {
    page.ui.editing = null;
    paint(root, page);
  }
}

function toggleMore(root: HTMLElement, page: Page): void {
  page.ui.more = !page.ui.more;
  paint(root, page);
  if (!page.ui.more || page.ui.dirs !== null || phone(page)) return;
  page.deps.listDirs().then(
    (dirs) => {
      page.ui.dirs = dirs;
      paint(root, page);
    },
    () => {
      page.ui.dirs = [];
      paint(root, page);
    },
  );
}

/** One click on the To do list: the row it is in, and which of its controls. */
function onClick(root: HTMLElement, page: Page, target: Element): void {
  const control = target.closest<HTMLElement>("[data-action]");
  const name = control?.dataset.action;
  if (name === "work-pair") {
    const pair = control?.dataset.pair;
    if ((pair === "active" || pair === "rest") && pair !== page.ui.pair) {
      page.ui.pair = pair;
      paint(root, page);
    }
    return;
  }
  if (!control || !name?.startsWith("todo-") || (control as HTMLButtonElement).disabled) return;
  if (name === "todo-more") return toggleMore(root, page);
  if (name === "todo-add") return void addItem(root, page);
  // As on the board: a click just after a repaint moved another row under
  // the pointer is dropped, never sent to whichever row moved into place.
  if (!page.deps.cards.guard.allowClick(Date.now())) return;
  const key = control.closest<HTMLElement>(".todo__row")?.dataset.row;
  const r = page.rows.find((x) => x.key === key);
  if (!r) return;
  const { deps } = page;
  const waiting = pendingName(control);
  switch (name) {
    case "todo-done":
      if (r.actionId) void run(root, page, r.key, waiting, "work_close", { id: r.actionId, how: "done" }, { overlay: [r.actionId, "done"] });
      return;
    case "todo-snooze": {
      const choice = snoozeChoices(Date.now()).find((c) => c.key === control.dataset.snooze);
      if (r.actionId && choice) void run(root, page, r.key, waiting, "work_due", { id: r.actionId, due: choice.due });
      return;
    }
    case "todo-reopen":
      if (r.actionId) void run(root, page, r.key, waiting, "work_reopen", { id: r.actionId }, { overlay: [r.actionId, "open"] });
      return;
    case "todo-start": {
      const item = page.view?.snapshot.actions.find((a) => a.id === r.actionId);
      if (!item) return;
      const task: FitTask = { kind: "action", source: item.source ?? null, link: item.link ?? null, here: page.view?.machine ?? null };
      const sendTo = sendToFor(page, task, taskText({ kind: "action", item }), "New session");
      deps.startFor({ ...startPreset(item, deps.actionPrompt?.() ?? ""), sendTo });
      return;
    }
    case "todo-address":
      if (r.pr) {
        const sendTo = sendToFor(page, { kind: "myPr", pr: r.pr }, taskText({ kind: "myPr", pr: r.pr }), "New session");
        deps.startFor({ prompt: addressPrompt(r.pr), machine: null, path: null, sendTo });
      }
      return;
    case "todo-open":
      if (r.session) deps.openSession(r.session);
      return;
    case "todo-link":
      if (r.link) pending.run(waiting, () => deps.invoke("open_url", { url: r.link })).catch((e) => deps.toast(String(e)));
      return;
    case "todo-review":
      if (r.pr) void review(root, page, r.key, waiting, r.pr);
      return;
    case "todo-forge": {
      const pr = r.pr;
      if (!pr) return;
      // A desktop assistant's own list may lack the main's PR: the row's address (http(s) only) is opened.
      const open = page.view?.role === "assistant" && !phone(page) ? () => deps.invoke("open_url", { url: pr.url }) : () => deps.invoke("open_review_pr", { forge: pr.forge, repo: pr.repo, number: pr.number });
      pending.run(waiting, open).catch((e) => deps.toast(String(e)));
      return;
    }
    case "todo-approve":
    case "todo-reject":
      if (r.run?.wait.kind === "approval") {
        const environmentIds = r.run.wait.environments.map((e) => e.id);
        void run(root, page, r.key, waiting, "work_deployment", { repo: r.run.repo, runId: r.run.runId, environmentIds, approve: name === "todo-approve" });
      }
      return;
    case "todo-edit":
      page.ui.editing = r.actionId ?? null;
      paint(root, page);
      root.querySelector<HTMLInputElement>(`.todo__row[data-row="${CSS.escape(r.key)}"] .todo__edit [name=title]`)?.focus();
      return;
    case "todo-cancel":
      page.ui.editing = null;
      paint(root, page);
      return;
    case "todo-save":
      return void saveEdit(root, page, r, control.closest(".todo__edit")!);
    case "todo-delete":
      if (r.actionId) {
        const id = r.actionId;
        void run(root, page, r.key, waiting, "work_close", { id, how: "deleted" }, { overlay: [id, "deleted"] }).then((ok) => {
          if (ok && page.ui.editing === id) {
            page.ui.editing = null;
            paint(root, page);
          }
        });
      }
      return;
  }
}

/**
 * What the form's Send to offers for `task`: the fitting sessions, the one
 * the rules pick (New when none matched), and Maya's brain asked when
 * the rules tie or match nothing while sessions run.
 */
function sendToFor(page: Page, task: FitTask, text: string, newLabel: string, onNew?: () => void): SendTo {
  const fit = fitSessions(task, page.board);
  const pick = page.deps.pickSession;
  const candidates = fit.tied.length > 1 ? fit.tied : fit.sessions.filter((c) => sendable(c).preselect);
  const check = needsCheck(fit) && pick ? pick(text, candidates.map(candidateOf)).catch(() => null) : undefined;
  return { sessions: fit.sessions, picked: fit.picked?.sessionId ?? null, check, newLabel, onNew };
}

/**
 * Review on a PR asking for the user's review: the form with the review
 * prompt when a running session fits (or Maya must check), whose New
 * review session reviews as before; otherwise the review starts at once.
 */
async function review(root: HTMLElement, page: Page, key: string, name: string | undefined, pr: ReviewPr): Promise<void> {
  const { deps } = page;
  const task: FitTask = { kind: "review", pr, clonesDir: deps.clonesDir?.() ?? null };
  const fit = fitSessions(task, page.board);
  if (!deps.reviewPrompt || (!fit.matched && !needsCheck(fit))) {
    // No form: the review starts at once, and the button waits on it.
    await pending.run(name, () => deps.review(pr)).catch((e) => deps.toast(String(e)));
    return;
  }
  if (page.ui.busy.has(key) || (name !== undefined && pending.running(name))) return;
  page.ui.busy.add(key);
  paint(root, page);
  const reviewPrompt = deps.reviewPrompt;
  let prompt: string | undefined;
  try {
    prompt = await pending.run(name, () => reviewPrompt(pr));
    if (prompt === undefined) return;
  } catch (e) {
    deps.toast(String(e));
    return;
  } finally {
    page.ui.busy.delete(key);
    paint(root, page);
  }
  const sendTo = sendToFor(page, task, taskText({ kind: "review", pr }), "New review session", () => deps.review(pr));
  deps.startFor({ prompt, machine: null, path: null, sendTo });
}

function onKey(root: HTMLElement, page: Page, ev: KeyboardEvent): void {
  const target = ev.target as HTMLElement;
  if (ev.key === "Enter" && target.matches(".todo__link")) {
    ev.preventDefault();
    onClick(root, page, target);
  } else if (ev.key === "Enter" && target.matches(".todo__input, .todo__more input")) {
    ev.preventDefault();
    void addItem(root, page);
  } else if (ev.key === "Escape" && target.matches(".todo__input, .todo__more *") && page.ui.more) {
    page.ui.more = false;
    paint(root, page);
  } else if (target.closest(".todo__edit") && (ev.key === "Escape" || (ev.key === "Enter" && target.matches("input")))) {
    ev.preventDefault();
    const name = ev.key === "Escape" ? "todo-cancel" : "todo-save";
    target.closest(".todo__edit")?.querySelector<HTMLElement>(`[data-action=${name}]`)?.click();
  }
}

/** The pane's listeners, once: the To do list's and the cards' (as on the board). */
function wire(root: HTMLElement, page: Page): void {
  root.addEventListener("click", (ev) => onClick(root, page, ev.target as Element));
  root.addEventListener("keydown", (ev) => onKey(root, page, ev));
  root.addEventListener("submit", (ev) => ev.preventDefault());
  // The To do list holds still under the pointer. Enter and leave do not
  // bubble: caught on the way down, and only the column's own.
  const todoColumn = (t: EventTarget | null) => t instanceof Element && t.matches(".column--todo");
  root.addEventListener("pointerenter", (ev) => todoColumn(ev.target) && startHold(page), true);
  root.addEventListener("pointerleave", (ev) => todoColumn(ev.target) && releaseHold(root, page), true);
  root.addEventListener("pointerdown", (ev) => {
    if (ev.target instanceof Element && ev.target.closest(".column--todo")) startHold(page);
  });
  // Through `page`, so a later render's deps are the ones used.
  wireCards(root, {
    get guard() {
      return page.deps.cards.guard;
    },
    act: (t) => page.deps.cards.act(t),
    newSession: () => page.deps.cards.newSession(),
    resumeSession: () => page.deps.cards.resumeSession(),
    pointer: (at) => page.deps.cards.pointer?.(at),
  });
}
