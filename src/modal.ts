import { invoke } from "@tauri-apps/api/core";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { answerGuard, stopButton, stopGuard } from "./answer";
import { composeMessage, makeAttachments, pastedFiles, renderChips, type Attachment } from "./attachments";
import { imageLinks, renderMarkdown } from "./markdown";
import { forgetImages } from "./images";
import { projectName } from "./format";
import { iconButton, iconElement } from "./icons";
import { MENU_PICK, renderMenu, type MenuPick } from "./menu";
import { keepEqualChildren, morph } from "./morph";
import { pending, pendingName } from "./pending";
import { CLAUDE_AGENT, renderChoice, type AgentInfo } from "./newsession";
import { OPEN_DELAY_MS, nextEnableDelay, sessionTicks } from "./options";
import type { Progress } from "./progress";
import { capabilitiesOf, harnessBadge, type Capabilities } from "./harness";
import { COMPACT_AT, STATE_LABEL, compactButton, prButton, prRef, remoteTitle, type AgentCommands, type Card, type CommandInfo, type Pick, type Turn, type ViewerTheme } from "./types";
import { renderToolTurn, resetToolUi } from "./toolturn";
import { composerKey, keyHint } from "./keys";
import { attachSlashMenu, type SlashMenu } from "./slash";
import { cachedCommands, commandsKey, rememberCommands } from "./slash-cache";
import { costText, hasReset, stageFor, usageStrip, type Stage } from "./usage";
import { renderAnsi } from "./ansi";
import type { LiveHandle, LiveOptions, LiveTarget, Reply } from "./live";
import { EXTRA_KEYS, type ExtraKey } from "./livekeys";
import { folderName } from "./nativeopen";

/**
 * Composer features the page turns on: the phone has a picker instead of
 * drag-and-drop, no keyboard to hint at in the menu, and a row of the keys
 * its on-screen keyboard lacks under a live terminal. It also shows the
 * agent's built-in commands at once, from its own copy, since its main
 * (an older one never answers) may be slow to send the machine's list.
 */
const composer = { attachButton: false, keyboardHints: true, terminalKeys: false, builtinCommands: false };

export function setComposerOptions(o: Partial<typeof composer>): void {
  Object.assign(composer, o);
}

/** Whether the panel's edges drag to resize it, and it opens at the size last dragged to. */
let panelResizable = true;

/**
 * Turns the panel's resizing off or on. The phone turns it off: its panel is
 * a pane filling the space under the top bar, a touch at the screen's edge
 * started a drag, and the size kept from it held every later session at
 * that height whatever the keyboard did.
 */
export function setPanelResizable(on: boolean): void {
  panelResizable = on;
}

/** The toggle's title: the look it switches to. */
export const THEME_TITLE: Record<ViewerTheme, string> = { chat: "Terminal look", terminal: "Chat look" };

let theme: ViewerTheme = "chat";

export function viewerTheme(): ViewerTheme {
  return theme;
}

/**
 * True when the viewer shows `card` as its live terminal: a session in a
 * terminal Maya hosts, in the terminal look; on another Maya, only when the
 * card says its terminal can be opened from here.
 */
export function isLive(card: Card, theme: ViewerTheme | undefined): boolean {
  return theme === "terminal" && !!card.native && (!card.machine || !!card.live);
}

let formatReplies = true;

/** Whether a live Claude terminal covers finished replies with rendered Markdown; applies to the next terminal that opens. */
export function formatsTerminalReplies(): boolean {
  return formatReplies;
}

export function setFormatTerminalReplies(on: boolean): void {
  formatReplies = on;
}

/** Sets the viewer's look; an open panel is redrawn at once. */
export function setViewerTheme(t: ViewerTheme): void {
  const before = theme;
  theme = t;
  // Into or out of the live terminal, the panel is drawn afresh, and the
  // history read again for the look it now shows.
  if (current && isLive(current.model.card, before) !== isLive(current.model.card, t)) {
    paint({ focusInput: true });
    void loadTurns({ force: true });
    return;
  }
  const root = document.querySelector<HTMLElement>("#modal-host .modal");
  if (!root) return;
  root.classList.toggle("modal--terminal", t === "terminal");
  const toggle = root.querySelector<HTMLButtonElement>(".modal__theme");
  if (toggle) {
    toggle.title = THEME_TITLE[t];
    toggle.setAttribute("aria-pressed", String(t === "terminal"));
  }
}

/** Saves the look in this Maya's config, as Settings does, and tells Settings. */
export async function saveViewerTheme(t: ViewerTheme): Promise<void> {
  const config = await invoke<Record<string, unknown>>("get_config");
  await invoke("set_config", { config: { ...config, viewerTheme: t } });
  window.dispatchEvent(new CustomEvent("maya:config-changed"));
}

/** How long a submitted rename shows over the board's card before the card wins again. */
export const RENAME_HOLD_MS = 10_000;

export interface ModalModel {
  card: Card;
  /** A rename just submitted: shown as the title until the board has it or `until` passes. */
  renamedTo?: { name: string; until: number };
  turns: Turn[];
  status: { ok: boolean; text: string; warn?: boolean } | null;
  draft: string;
  /** Index of the next unanswered question when the session is asking one. */
  next?: number;
  /** Files the next message will point the session at. */
  attachments?: Attachment[];
  /** The viewer's look; chat when absent. */
  theme?: ViewerTheme;
  /** The card's agent with its model list, for the Model and Effort pickers; absent until listed. */
  agent?: AgentInfo;
  /** The session's slash commands for the list above the message box; absent until known. */
  commands?: CommandInfo[];
  /** The live look's latest-reply panel shows only its header. */
  replyFolded?: boolean;
  /** No history read has landed yet for this viewer: the reply panel says Loading, not "No reply yet". */
  historyLoading?: boolean;
}

export interface ModalHandlers {
  onSend(text: string): void;
  onTerminal(): void;
  onClose(): void;
  /** Answer the question on screen from the menu; `el` is the row or box it came from. */
  onPick(questionIndex: number, pick: Pick, el: HTMLElement): void;
  /** Stop the session's turn (Esc in its terminal). */
  onStop(button: HTMLButtonElement): void;
  /** Change the running session's model and/or effort (each typed as a slash command), in one go. */
  onSetOptions(options: ["model" | "effort", string][]): void;
  /** Send Shift+Tab to the session to move it to its next permission mode. */
  onCycleMode(): void;
  /** Switch between the chat and the terminal look. */
  onToggleTheme?(): void;
  /** Open the session's pull request in the browser. */
  onOpenPr(): void;
  /** Give the session a new name (typed as `/rename`). */
  onRename(name: string): void;
  /** Type a `/command` or `!` shell line from the composer into the session's terminal. */
  onCommand(text: string): void;
  /** Compact the session's context (typed as `/compact`). */
  onCompact(): void;
  /** Open an http(s) link from a rendered turn in the browser. */
  onOpenLink(url: string): void;
  /** Drop an attachment from the composer. */
  onRemoveAttachment?(path: string): void;
  /** Files pasted into the composer, to be saved and attached. */
  onPasteFiles?(files: { name: string; file: File }[]): void;
  /** Type one of the extra keys into the live terminal. */
  onLiveKey?(key: ExtraKey): void;
  /** Fold or unfold the latest reply over the live terminal. */
  onToggleReply?(): void;
}

/** The newest thing the agent said: its last turn that is no notice. */
export function lastReply(turns: Turn[]): Turn | undefined {
  for (let i = turns.length - 1; i >= 0; i--) {
    const t = turns[i];
    if (t.kind === "assistant" && !t.notice) return t;
  }
  return undefined;
}

/** A short tag for a text, so a repaint knows a reply apart from the one before it. */
function textTag(text: string): string {
  let h = 5381;
  for (let i = 0; i < text.length; i++) h = ((h << 5) + h + text.charCodeAt(i)) | 0;
  return `${text.length}:${(h >>> 0).toString(36)}`;
}

/**
 * The latest reply over the live terminal, in Markdown with the session's
 * images: a header with a fold button, and the reply unless it is folded.
 * The body is keyed by the reply's text, so a repaint keeps it (and its
 * hover, selection and scroll) until another reply takes its place.
 */
function renderReply(m: ModalModel, h: ModalHandlers): HTMLElement {
  const section = el("section", m.replyFolded ? "modal__reply modal__reply--folded" : "modal__reply");
  const head = el("div", "modal__reply-head");
  head.append(el("span", "modal__reply-title", "Latest reply"));
  const fold = el("button", "modal__reply-fold", m.replyFolded ? "▸" : "▾");
  fold.type = "button";
  fold.dataset.action = "fold-reply";
  fold.title = m.replyFolded ? "Show the latest reply" : "Fold the latest reply";
  fold.setAttribute("aria-label", fold.title);
  fold.setAttribute("aria-expanded", String(!m.replyFolded));
  // Taking no focus, the terminal keeps it and a phone's keyboard stays up.
  fold.addEventListener("pointerdown", (e) => e.preventDefault());
  fold.addEventListener("mousedown", (e) => e.preventDefault());
  fold.addEventListener("click", () => h.onToggleReply?.());
  head.append(fold);
  section.append(head);
  if (m.replyFolded) return section;
  const reply = lastReply(m.turns);
  const body = el("div", "modal__reply-body turn__text");
  if (reply) {
    body.dataset.key = `reply:${textTag(reply.text)}`;
    body.append(renderMarkdown(reply.text, { images: { kind: "session", sessionId: m.card.sessionId } }));
  } else {
    body.dataset.key = m.historyLoading ? "reply:loading" : "reply:none";
    body.classList.add("modal__reply-body--empty");
    body.textContent = m.historyLoading ? "Loading…" : "No reply yet.";
  }
  section.append(body);
  section.addEventListener("click", (ev) => {
    const a = (ev.target as Element).closest("a[href]");
    if (!a) return;
    ev.preventDefault();
    h.onOpenLink(a.getAttribute("href") ?? "");
  });
  return section;
}

/**
 * The session name as a heading that turns into an input on click. Enter
 * commits a changed, non-blank name; Escape, or leaving the field, cancels.
 * Escape is stopped here so the modal's own Escape handler does not close it.
 */
function renderTitle(name: string, h: ModalHandlers): HTMLElement {
  const title = el("h2", "modal__title", name);
  title.title = "Click to rename this session";
  title.tabIndex = 0;
  const edit = () => {
    const input = document.createElement("input");
    input.type = "text";
    input.className = "modal__title-input";
    input.value = name;
    input.maxLength = 60;
    let done = false;
    const finish = (commit: boolean) => {
      if (done) return;
      done = true;
      const next = input.value.trim();
      input.replaceWith(title);
      if (commit && next && next !== name) h.onRename(next);
    };
    input.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        finish(true);
      } else if (ev.key === "Escape") {
        ev.preventDefault();
        ev.stopPropagation();
        finish(false);
      }
    });
    input.addEventListener("blur", () => finish(false));
    title.replaceWith(input);
    input.focus();
    input.select();
  };
  title.addEventListener("click", edit);
  title.addEventListener("keydown", (ev) => {
    if (ev.key === "Enter") edit();
  });
  return title;
}

/**
 * The Model and Effort pickers and the Cycle mode button the agent has, or
 * nothing when it has none. The pickers start blank so a background repaint
 * never re-applies a choice; Apply sends each one that was changed and
 * clears them.
 */
function renderTweaks(h: ModalHandlers, caps: Capabilities, info: AgentInfo, sessionId: string, cardModel?: string | null): HTMLElement | null {
  const row = el("div", "modal__tweaks");
  const selects: ["model" | "effort", HTMLSelectElement][] = [];
  if (caps.modelSwitch && info.models.length > 0) {
    const model = renderChoice("model", "", info.models.map((m) => [m.id, m.label]), "", "Model");
    selects.push(["model", model.querySelector("select")!]);
    row.append(model);
  }
  // Efforts that differ by model (OpenCode's variants) are the card's own model's.
  const own = cardModel ? info.models.find((m) => m.id === cardModel)?.efforts ?? [] : [];
  const efforts = own.length > 0 ? own : info.efforts;
  if (caps.effortSwitch && efforts.length > 0) {
    const effort = renderChoice("effort", "", efforts.map((v) => [v, v]), "", "Effort");
    selects.push(["effort", effort.querySelector("select")!]);
    row.append(effort);
  }
  if (selects.length > 0) {
    const apply = el("button", "card__btn", "Apply");
    apply.type = "button";
    apply.dataset.action = "apply";
    apply.dataset.pending = `viewer-apply:${sessionId}`;
    // While Apply runs its spinner keeps it disabled; a choice made meanwhile
    // is what it ends as, so the next Apply can send it.
    const sync = () => {
      apply.disabled = selects.every(([, sel]) => sel.value === "");
      pending.apply(row);
    };
    for (const [, sel] of selects) sel.addEventListener("change", sync);
    apply.addEventListener("click", () => {
      if (apply.disabled || pending.running(apply.dataset.pending!)) return;
      const picked: ["model" | "effort", string][] = [];
      for (const [name, sel] of selects) {
        if (sel.value) picked.push([name, sel.value]);
        sel.value = "";
      }
      if (picked.length > 0) h.onSetOptions(picked);
      sync();
    });
    sync();
    row.append(apply);
  }
  if (caps.modeCycle) {
    const cycle = el("button", "card__btn", "Cycle mode");
    cycle.type = "button";
    cycle.dataset.action = "cycle-mode";
    cycle.dataset.pending = `viewer-mode:${sessionId}`;
    cycle.title = info.harness === "opencode" ? "Switches between the build and plan agents." : "Sends Shift+Tab to the terminal: the next mode. Check the terminal to see which.";
    cycle.addEventListener("click", () => h.onCycleMode());
    row.append(cycle);
  }
  return row.childElementCount > 0 ? row : null;
}

/** Where the panel size the user dragged is kept, across opens and restarts. */
export const PANEL_SIZE_KEY = "maya.modal.size";
/** The smallest panel resizing allows (the stylesheet's min-width and min-height). */
export const PANEL_MIN = { width: 480, height: 360 };

export interface PanelSize {
  width: number;
  height: number;
}

/** A size worth keeping: two finite numbers, at least `PANEL_MIN`. */
export function panelSize(width: unknown, height: unknown): PanelSize | null {
  const w = Number(width);
  const h = Number(height);
  if (!Number.isFinite(w) || !Number.isFinite(h) || w < PANEL_MIN.width || h < PANEL_MIN.height) return null;
  return { width: Math.round(w), height: Math.round(h) };
}

/** Parses a stored size; anything odd is ignored. */
export function parsePanelSize(raw: string | null): PanelSize | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as { width?: unknown; height?: unknown } | null;
    return panelSize(v?.width, v?.height);
  } catch {
    return null;
  }
}

/**
 * The size written inline on the panel while an edge was dragged. The
 * rendered size is not used: the stylesheet clamps it to the window, and
 * a smaller window must not overwrite the chosen size.
 */
export function draggedPanelSize(panel: HTMLElement): PanelSize | null {
  return panelSize(parseFloat(panel.style.width), parseFloat(panel.style.height));
}

function loadPanelSize(): PanelSize | null {
  try {
    return parsePanelSize(localStorage.getItem(PANEL_SIZE_KEY));
  } catch {
    return null;
  }
}

function savePanelSize(size: PanelSize): void {
  try {
    localStorage.setItem(PANEL_SIZE_KEY, JSON.stringify(size));
  } catch {
    // Storage may be off; the size then lasts for this open only.
  }
}

/** Gives the panel the size last dragged to, if any; the stylesheet clamps it to the window. */
export function applyPanelSize(panel: HTMLElement, size: PanelSize | null): void {
  if (!size) return;
  panel.style.width = `${size.width}px`;
  panel.style.height = `${size.height}px`;
}

/**
 * Pins the panel where it is before an edge is dragged. Centred, a drag of
 * an edge would move the panel's centre too, doubling the change and
 * running the edge away from the pointer. Pinned, only the dragged edges
 * move; the next open is centred again at the size kept.
 */
export function anchorPanel(root: HTMLElement, panel: HTMLElement): void {
  if (root.classList.contains("modal--anchored")) return;
  const r = panel.getBoundingClientRect();
  const host = root.getBoundingClientRect();
  root.classList.add("modal--anchored");
  placePanel(panel, { left: Math.max(0, r.left - host.left), top: Math.max(0, r.top - host.top) });
}

export interface PanelBox {
  left: number;
  top: number;
  width?: number;
  height?: number;
}

/** Puts a pinned panel at `left`, `top` (and the size given), kept inside the window. */
function placePanel(panel: HTMLElement, box: PanelBox): void {
  panel.style.left = `${box.left}px`;
  panel.style.top = `${box.top}px`;
  if (box.width !== undefined) panel.style.width = `${box.width}px`;
  if (box.height !== undefined) panel.style.height = `${box.height}px`;
  // No edge can go past the window's.
  panel.style.maxWidth = `calc(100vw - ${box.left + 8}px)`;
  panel.style.maxHeight = `calc(100vh - ${box.top + 8}px)`;
}

/**
 * Where a pinned panel of `width` by `height` at `left`, `top` moves so it
 * fits a window of `viewport` again: the size itself is left alone, so the
 * size kept is not overwritten by a window that shrank for a while.
 */
export function fitPosition(box: Required<PanelBox>, viewport: { width: number; height: number }): { left: number; top: number } {
  return {
    left: Math.max(0, Math.min(box.left, viewport.width - box.width - 8)),
    top: Math.max(0, Math.min(box.top, viewport.height - box.height - 8)),
  };
}

/** Moves a pinned panel back inside the window after the window changed size. */
export function fitAnchoredPanel(panel: HTMLElement): void {
  const root = panel.parentElement;
  if (!root?.classList.contains("modal--anchored")) return;
  const r = panel.getBoundingClientRect();
  const box = {
    left: parseFloat(panel.style.left) || 0,
    top: parseFloat(panel.style.top) || 0,
    width: parseFloat(panel.style.width) || r.width,
    height: parseFloat(panel.style.height) || r.height,
  };
  placePanel(panel, fitPosition(box, { width: window.innerWidth, height: window.innerHeight }));
}

/** How far outside the panel's edge the resize band reaches, in pixels. */
export const EDGE_OUT_PX = 6;
/** How far inside the panel's edge the resize band reaches: the border and a little more. */
export const EDGE_IN_PX = 4;

/** Which of the panel's edges a pointer is on; a corner is two of them. */
export interface Edges {
  left: boolean;
  right: boolean;
  top: boolean;
  bottom: boolean;
}

/**
 * The edges under a pointer at (x, y), or null away from them. The band
 * runs a little outside the panel (over the backdrop) and a little inside
 * it (the border), like a window's invisible resize frame.
 */
export function edgesAt(rect: DOMRect, x: number, y: number): Edges | null {
  const within = x >= rect.left - EDGE_OUT_PX && x <= rect.right + EDGE_OUT_PX && y >= rect.top - EDGE_OUT_PX && y <= rect.bottom + EDGE_OUT_PX;
  if (!within) return null;
  const e = {
    left: x <= rect.left + EDGE_IN_PX,
    right: x >= rect.right - EDGE_IN_PX,
    top: y <= rect.top + EDGE_IN_PX,
    bottom: y >= rect.bottom - EDGE_IN_PX,
  };
  return e.left || e.right || e.top || e.bottom ? e : null;
}

/** The resize cursor for `edges`: a diagonal at a corner, else across the edge. */
export function cursorFor(e: Edges): string {
  if ((e.left && e.top) || (e.right && e.bottom)) return "nwse-resize";
  if ((e.right && e.top) || (e.left && e.bottom)) return "nesw-resize";
  return e.left || e.right ? "ew-resize" : "ns-resize";
}

/**
 * Where a drag of `edges` by (dx, dy) puts a pinned panel that started at
 * `start`: the dragged edges follow the pointer, the others stay, and the
 * panel stays at least `PANEL_MIN` and inside a window of `viewport`.
 */
export function edgeDrag(start: Required<PanelBox>, e: Edges, dx: number, dy: number, viewport: { width: number; height: number }): Required<PanelBox> {
  let { left, top, width, height } = start;
  const right = left + width;
  const bottom = top + height;
  if (e.left) {
    left = Math.min(Math.max(0, start.left + dx), right - PANEL_MIN.width);
    width = right - left;
  } else if (e.right) {
    width = Math.min(Math.max(PANEL_MIN.width, start.width + dx), viewport.width - left);
  }
  if (e.top) {
    top = Math.min(Math.max(0, start.top + dy), bottom - PANEL_MIN.height);
    height = bottom - top;
  } else if (e.bottom) {
    height = Math.min(Math.max(PANEL_MIN.height, start.height + dy), viewport.height - top);
  }
  return { left, top, width, height };
}

/** How long after a resize ends a click on the backdrop is still the drag's own release. */
export const RESIZE_CLICK_GRACE_MS = 300;

/**
 * Gives the panel the size last dragged to and edges that drag, when the
 * panel is resizable. Returns whether a backdrop click at `now` is the
 * release of such a drag.
 */
function makeResizable(root: HTMLElement, panel: HTMLElement): (now: number) => boolean {
  if (!panelResizable) return () => false;
  applyPanelSize(panel, loadPanelSize());
  return installEdgeResize(root, panel);
}

/**
 * Lets any edge or corner of the panel be dragged, like a window's frame:
 * the pointer shows the resize cursor over the band, the border lights up,
 * and a press there pins the panel and moves only the dragged edges.
 * Returns whether a backdrop click at `now` is the release of such a drag.
 */
function installEdgeResize(root: HTMLElement, panel: HTMLElement): (now: number) => boolean {
  let dragging = false;
  let endedAt = -Infinity;
  const hover = (ev: PointerEvent) => {
    if (dragging) return;
    const edges = edgesAt(panel.getBoundingClientRect(), ev.clientX, ev.clientY);
    root.style.cursor = edges ? cursorFor(edges) : "";
    root.classList.toggle("modal--edge", edges !== null);
  };
  root.addEventListener("pointermove", hover);
  root.addEventListener("pointerleave", () => {
    if (!dragging) root.classList.remove("modal--edge");
  });
  root.addEventListener("pointerdown", (ev: PointerEvent) => {
    if (ev.button !== 0) return;
    const edges = edgesAt(panel.getBoundingClientRect(), ev.clientX, ev.clientY);
    if (!edges) return;
    ev.preventDefault();
    anchorPanel(root, panel);
    const r = panel.getBoundingClientRect();
    const start = { left: parseFloat(panel.style.left) || 0, top: parseFloat(panel.style.top) || 0, width: r.width, height: r.height };
    const origin = { x: ev.clientX, y: ev.clientY };
    dragging = true;
    if (ev.pointerId !== undefined) root.setPointerCapture?.(ev.pointerId);
    const move = (e: PointerEvent) =>
      placePanel(panel, edgeDrag(start, edges, e.clientX - origin.x, e.clientY - origin.y, { width: window.innerWidth, height: window.innerHeight }));
    const end = () => {
      root.removeEventListener("pointermove", move);
      root.removeEventListener("pointerup", end);
      root.removeEventListener("pointercancel", end);
      dragging = false;
      endedAt = Date.now();
    };
    root.addEventListener("pointermove", move);
    root.addEventListener("pointerup", end);
    root.addEventListener("pointercancel", end);
  });
  return (now) => dragging || now - endedAt < RESIZE_CLICK_GRACE_MS;
}

let panelObserver: ResizeObserver | null = null;
let panelFitter: (() => void) | null = null;

/**
 * For the panel on screen: remembers every size it is dragged to, and
 * keeps it inside the window when the window changes size. `null` stops
 * watching the previous one.
 */
function watchPanelSize(panel: HTMLElement | null): void {
  panelObserver?.disconnect();
  panelObserver = null;
  if (panelFitter) window.removeEventListener("resize", panelFitter);
  panelFitter = null;
  if (!panel) return;
  panelFitter = () => fitAnchoredPanel(panel);
  window.addEventListener("resize", panelFitter);
  if (typeof ResizeObserver === "undefined") return;
  const head = panel.querySelector<HTMLElement>(".modal__head");
  panelObserver = new ResizeObserver((entries) => {
    for (const entry of entries) {
      if (entry.target === head) {
        // A head not laid out yet reports 0: keep the stage it has.
        if (entry.contentRect.width > 0) applyStage(panel, entry.contentRect.width);
        continue;
      }
      const size = draggedPanelSize(panel);
      if (size) savePanelSize(size);
    }
  });
  panelObserver.observe(panel);
  if (head) panelObserver.observe(head);
}

/** The card each usage strip on screen was drawn from, so a stage change can redraw it. */
const stripCards = new WeakMap<HTMLElement, Card>();

function strip(card: Card, stage: Stage, nowMs: number): HTMLElement {
  const s = usageStrip(card, stage, nowMs);
  stripCards.set(s, card);
  return s;
}

/**
 * Draws the header's usage strip for `card` (by default the one already
 * there) at the head's stage, replacing the old one only when it reads
 * differently, so a tooltip being read is not torn down for nothing.
 */
function redrawStrip(root: HTMLElement, card?: Card): void {
  const old = root.querySelector<HTMLElement>(".modal__titles .usage");
  const from = card ?? (old ? stripCards.get(old) : undefined);
  if (!old || !from) return;
  const stage = (root.querySelector<HTMLElement>(".modal__head")?.dataset.stage as Stage | undefined) ?? "wide";
  const next = strip(from, stage, Date.now());
  if (next.outerHTML !== old.outerHTML) old.replaceWith(next);
  else stripCards.set(old, from);
}

/** Swaps the status line under the prompt for `card`'s, only when it reads differently. */
function redrawFoot(root: HTMLElement, card: Card): void {
  const old = root.querySelector<HTMLElement>(".modal__statusline--foot");
  if (!old) return;
  const next = statusFoot(card, Date.now());
  if (next.outerHTML !== old.outerHTML) old.replaceWith(next);
}

/**
 * Sets the header's stage from its width (`data-stage` on `.modal__head`,
 * which the header's CSS reads) and redraws the strip when the stage moved.
 */
export function applyStage(root: HTMLElement, widthPx: number): void {
  const head = root.querySelector<HTMLElement>(".modal__head");
  if (!head) return;
  const stage = stageFor(widthPx);
  if (head.dataset.stage === stage && root.querySelector<HTMLElement>(".modal__titles .usage")?.dataset.stage === stage) return;
  head.dataset.stage = stage;
  redrawStrip(root);
}

/** True when the composer holds a line for the terminal: a `/command` or a `!` shell line. */
export function isTerminalCommand(text: string): boolean {
  const first = text.trimStart()[0];
  return first === "/" || first === "!";
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
}

/** "4s", "12m 4s", "1h 2m": how long a session has worked. A clock running ahead reads 0s. */
export function workingFor(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${s % 60}s`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

/** "✻ Working… (12m 4s)" while the session works, from `stateSince`; null otherwise. */
export function workingText(card: Card, nowMs: number): string | null {
  return card.state === "working" ? `✻ Working… (${workingFor(nowMs - card.stateSince)})` : null;
}

/** The terminal look's status line: the session's own recorded line when it has one; otherwise Maya's: model · folder · branch · PR · ctx %, then the account limits ("5h reset" once a window's reset passed) and the cost, each when known. */
export function statusLine(card: Card, nowMs: number = Date.now()): string {
  if (typeof card.statusLine === "string" && card.statusLine !== "") return card.statusLine;
  const pr = card.pr ? `${card.pr.forge === "gitlab" ? "MR" : "PR"} ${prRef(card.pr)}` : null;
  const windows = (card.limits?.windows ?? []).map((w) => (hasReset(w, nowMs) ? `${w.label} reset` : `${w.label} ${w.percent}%`));
  const cost = card.usage?.cost ? costText(card.usage.cost) : null;
  return [card.model, projectName(card.cwd), card.branch, pr, card.context ? `ctx ${card.context.percent}%` : null, ...windows, cost].filter(Boolean).join(" · ");
}

/** The foot under the prompt: the recorded line's colours kept, or Maya's own line as plain text. */
function statusFoot(card: Card, nowMs: number): HTMLElement {
  const recorded = typeof card.statusLine === "string" && card.statusLine !== "";
  const foot = el("div", recorded ? "modal__statusline modal__statusline--foot modal__statusline--recorded" : "modal__statusline modal__statusline--foot");
  if (recorded) foot.append(renderAnsi(statusLine(card)));
  else foot.textContent = statusLine(card, nowMs);
  return foot;
}

/**
 * The phone's row of extra keys under the live terminal: the keys its
 * on-screen keyboard cannot send. Raw starts hidden: it shows once the
 * terminal mounted there formats (see `syncLive`).
 */
function renderLiveKeys(h: ModalHandlers): HTMLElement {
  const row = el("div", "modal__keys");
  for (const [key, label] of EXTRA_KEYS) {
    const button = el("button", "card__btn", label);
    button.type = "button";
    button.dataset.key = key;
    if (key === "raw") button.hidden = true;
    // Taking no focus, the terminal keeps it and the keyboard stays up.
    button.addEventListener("pointerdown", (e) => e.preventDefault());
    button.addEventListener("mousedown", (e) => e.preventDefault());
    button.addEventListener("click", () => h.onLiveKey?.(key));
    row.append(button);
  }
  return row;
}

/** The chat look's part of it, beside the header's folder, PR and ctx %: model · branch. */
export function headStatus(card: Card): string {
  return [card.model, card.branch].filter(Boolean).join(" · ");
}

export function renderModal(m: ModalModel, h: ModalHandlers, nowMs: number = Date.now()): HTMLElement {
  const root = el("div", m.theme === "terminal" ? "modal modal--terminal" : "modal");
  const backdrop = el("div", "modal__backdrop");
  const panel = el("section", "modal__panel");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-modal", "true");
  const resizing = makeResizable(root, panel);
  // A press just outside the panel starts a resize, not a dismissal.
  backdrop.addEventListener("click", () => {
    if (!resizing(Date.now())) h.onClose();
  });

  const head = el("header", "modal__head");
  const titles = el("div", "modal__titles");
  const claude = m.card.harness === "claude-code";
  const caps = capabilitiesOf(m.card.harness);
  titles.append(renderTitle(m.renamedTo?.name ?? m.card.name, h));
  if (m.card.machine) {
    const remote = el("span", "card__remote");
    remote.title = remoteTitle(m.card.machine, m.card.machineAddress, m.card.machinePlatform, m.card.terminal);
    remote.append(iconElement("remote", 12));
    titles.append(remote);
  }
  titles.append(el("span", "modal__project", projectName(m.card.cwd)));
  titles.append(harnessBadge(m.card.harness, "modal__harness"));
  if (m.card.pr) {
    const pr = prButton(m.card.pr);
    pr.dataset.pending = `viewer-pr:${m.card.sessionId}`;
    pr.addEventListener("click", () => h.onOpenPr());
    titles.append(pr);
  }
  titles.append(strip(m.card, "wide", nowMs));
  if (m.card.context && caps.compact && m.card.context.percent >= COMPACT_AT) {
    const compact = compactButton("card__btn", `viewer-compact:${m.card.sessionId}`);
    compact.addEventListener("click", () => h.onCompact());
    titles.append(compact);
  }
  titles.append(el("span", "modal__statusline modal__statusline--head", headStatus(m.card)));
  const state = el("span", `modal__state modal__state--${m.card.state}`, STATE_LABEL[m.card.state]);
  const close = el("button", "modal__close", "×");
  close.type = "button";
  close.dataset.action = "close";
  close.setAttribute("aria-label", "Close");
  close.addEventListener("click", () => h.onClose());
  const look = el("button", "modal__theme", ">_");
  look.type = "button";
  look.dataset.action = "theme";
  look.title = THEME_TITLE[m.theme ?? "chat"];
  look.setAttribute("aria-label", "Switch the viewer's look");
  look.setAttribute("aria-pressed", String(m.theme === "terminal"));
  look.addEventListener("click", () => h.onToggleTheme?.());
  head.append(titles, state, look, close);
  panel.append(head);

  if (isLive(m.card, m.theme)) {
    // The session's own terminal, typed into directly: it asks and answers there.
    // One on another Maya keeps its host's size, so a wide one scrolls sideways.
    // The latest reply sits above it, read as Markdown.
    panel.append(renderReply(m, h));
    panel.append(el("div", m.card.machine ? "modal__live modal__live--remote" : "modal__live"));
    if (composer.terminalKeys) panel.append(renderLiveKeys(h));
    panel.append(statusFoot(m.card, nowMs));
    if (m.status) panel.append(el("div", `modal__status modal__status--${m.status.warn ? "warn" : m.status.ok ? "ok" : "error"}`, m.status.text));
    root.append(backdrop, panel);
    return root;
  }

  const menu = renderMenu(m.card, m.next ?? 0, { enabled: nowMs - m.card.stateSince >= OPEN_DELAY_MS, keyboardHints: composer.keyboardHints });
  if (m.card.state === "awaiting") {
    const banner = el("div", "modal__banner");
    const prose = m.card.awaiting?.kind === "text";
    const remote = !!m.card.machine;
    // A Native session's terminal is this viewer's other look, not a window,
    // when the terminal look would show it live.
    const native = isLive(m.card, "terminal");
    const answerable = !!menu;
    const text = answerable
      ? remote || native
        ? "This session is asking. Answer below."
        : "This session is asking. Answer below or in its terminal."
      : prose
        ? remote || native
          ? `This session asked you something. Reply below. "${m.card.awaiting?.detail ?? ""}"`
          : `This session asked you something. Reply below or in its terminal. "${m.card.awaiting?.detail ?? ""}"`
        : native
          ? "This session is waiting for a decision in its terminal. Switch to the terminal look to answer it."
          : remote
            ? `This session is waiting for a decision on ${m.card.machine}. Answer it there before replying.`
            : "This session is waiting for a decision in its terminal. Answer it there before replying.";
    banner.append(el("span", "", text));
    if (!remote && !native) {
      const open = el("button", "card__btn", "Open terminal");
      open.type = "button";
      open.dataset.pending = `viewer-terminal:${m.card.sessionId}`;
      open.addEventListener("click", () => h.onTerminal());
      banner.append(open);
    }
    panel.append(banner);
  }

  const history = el("div", "modal__history");
  if (m.turns.length === 0) history.append(el("div", "modal__empty", "No transcript found."));
  for (const t of m.turns) {
    if (t.kind === "tool" && !t.notice) {
      history.append(renderToolTurn(t));
      continue;
    }
    const kind = t.notice ? "notice" : t.kind;
    const turn = el("div", `turn turn--${kind}`);
    // The terminal look's markers; the chat look hides them.
    const mark = { user: ">", assistant: "⏺", tool: "⏺", peer: "", notice: "" }[kind];
    if (mark) turn.append(el("span", "turn__mark", mark));
    const who = { user: "You", assistant: "Claude", peer: "From another session", tool: "", notice: "" }[kind];
    if (who) turn.append(el("div", "turn__who", who));
    const text = el("div", "turn__text");
    if (kind === "tool" || kind === "notice") text.textContent = t.text;
    // Only what the agent wrote shows its images; a user turn shows the fallback.
    else text.append(renderMarkdown(t.text, kind === "user" ? {} : { images: { kind: "session", sessionId: m.card.sessionId } }));
    turn.append(text);
    history.append(turn);
  }
  const working = workingText(m.card, nowMs);
  if (working) history.append(el("div", "modal__working", working));
  history.addEventListener("click", (ev) => {
    const a = (ev.target as Element).closest("a[href]");
    if (!a) return;
    ev.preventDefault();
    h.onOpenLink(a.getAttribute("href") ?? "");
  });
  panel.append(history);
  const tweaks = renderTweaks(h, caps, m.agent ?? (claude ? CLAUDE_AGENT : { harness: m.card.harness, models: [], efforts: [], modes: [] }), m.card.sessionId, m.card.model);
  if (tweaks) panel.append(tweaks);

  const stop = stopButton(m.card, nowMs, "card__btn modal__stop", "icon", `viewer-stop:${m.card.sessionId}`);
  stop?.addEventListener("click", () => h.onStop(stop));
  if (menu) {
    // While the session asks, the menu stands in for the composer: typed
    // words go through its own row, never as a bare line.
    menu.addEventListener(MENU_PICK, (ev) => {
      const { questionIndex, pick } = (ev as CustomEvent<MenuPick>).detail;
      h.onPick(questionIndex, pick, ev.target as HTMLElement);
    });
    const q = m.next ?? 0;
    for (const row of menu.querySelectorAll<HTMLElement>("[data-action=pick]")) {
      const kind = row.dataset.pick;
      if (kind === "option") row.dataset.pending = pickName(m.card, q, { kind: "option", index: Number(row.dataset.index) });
      else if (kind === "chat") row.dataset.pending = pickName(m.card, q, { kind: "chat" });
    }
    menu.querySelector("button[data-action=own]")?.setAttribute("data-pending", pickName(m.card, q, { kind: "own", text: "" }));
    menu.querySelector("button[data-action=options]")?.setAttribute("data-pending", pickName(m.card, q, { kind: "options", indexes: [] }));
    if (stop) menu.querySelector(".menu__foot")?.append(stop);
    panel.append(menu);
    panel.append(statusFoot(m.card, nowMs));
  } else {
    // Every card takes replies: they are typed into the session's terminal, with
    // a Claude session's inbox as the fallback.
    const attachments = m.attachments ?? [];
    panel.append(renderChips(attachments, (path) => h.onRemoveAttachment?.(path)));
    const form = el("div", "modal__composer");
    const prompt = el("span", "modal__prompt", ">");
    const ta = el("textarea", "modal__input");
    // Promise only the terminal lines this agent takes (see `caps`).
    const runs = [caps.slashLines && "/commands", caps.shellLines && "!shell lines"].filter(Boolean).join(" and ");
    ta.placeholder = claude
      ? `Message this session… (${keyHint("send", "Send")}, paste or drop files to attach; a /command or !shell line is typed into its terminal)`
      : `Message this session… (${keyHint("send", "Send")}; typed into its terminal as one line${runs ? `, so ${runs} run there` : ""})`;
    ta.value = m.draft;
    ta.rows = 3;
    const trySend = () => {
      // A /command or !shell line the agent takes is for the agent itself,
      // not a message: it is typed into the terminal. Any other line is a reply.
      const line = ta.value.trim();
      if (isTerminalCommand(line) && (line.startsWith("/") ? caps.slashLines : caps.shellLines)) {
        h.onCommand(line);
        return;
      }
      // Read at send time: a repaint keeps this composer but brings new chips.
      const text = composeMessage(ta.value, m.attachments ?? []);
      if (text) h.onSend(text);
    };
    ta.addEventListener("paste", (ev) => {
      const items = ev.clipboardData?.items;
      if (!items) return;
      const files = pastedFiles(items, Date.now());
      if (files.length === 0) return;
      ev.preventDefault();
      h.onPasteFiles?.(files);
    });
    const menu = caps.slashLines ? attachSlashMenu(ta) : null;
    if (menu) {
      menu.setCommands(m.commands ?? []);
      slashMenus.set(menu.element, menu);
    }
    ta.addEventListener("keydown", (ev) => {
      if (menu?.onKey(ev)) return;
      composerKey(ev, ta, trySend);
    });
    const send = el("button", "card__btn card__btn--primary", "Send");
    send.type = "button";
    send.dataset.action = "send";
    send.dataset.pending = `viewer-send:${m.card.sessionId}`;
    send.addEventListener("click", trySend);
    // Attach and Stop sit in a column beside the box. Stop's slot keeps its
    // place with nothing to stop, so the box keeps its width as turns come
    // and go.
    const side = el("div", "modal__side");
    if (composer.attachButton) {
      const pick = el("input", "modal__file");
      pick.type = "file";
      pick.multiple = true;
      pick.hidden = true;
      pick.addEventListener("change", () => {
        const files = [...(pick.files ?? [])].map((file) => ({ name: file.name, file }));
        if (files.length > 0) h.onPasteFiles?.(files);
        pick.value = "";
      });
      const attach = iconButton("attach", "Attach files", "card__btn modal__attach");
      attach.dataset.action = "attach";
      attach.addEventListener("click", () => pick.click());
      side.append(attach);
      form.append(prompt, ta, pick);
    } else {
      form.append(prompt, ta);
    }
    const slot = el("div", "modal__stop-slot");
    if (stop) slot.append(stop);
    side.append(slot);
    form.append(side, send);
    if (menu) form.append(menu.element);
    panel.append(form);
    panel.append(statusFoot(m.card, nowMs));
  }
  if (m.status) panel.append(el("div", `modal__status modal__status--${m.status.warn ? "warn" : m.status.ok ? "ok" : "error"}`, m.status.text));

  root.append(backdrop, panel);
  return root;
}

/**
 * Updates an already-rendered modal from a fresh render without touching the
 * composer, so focus, caret, selection and a half-typed draft survive
 * background refreshes. History, state badge, banner and status line are
 * transplanted from `fresh`; so is the composer's Stop slot, and the menu
 * only when it is for another question or came out of the open delay.
 */
export function patchModal(root: HTMLElement, fresh: HTMLElement): void {
  const panel = root.querySelector(".modal__panel");
  const freshPanel = fresh.querySelector(".modal__panel");
  if (!panel || !freshPanel) return;

  const swap = (selector: string, before?: string) => {
    const old = panel.querySelector(selector);
    const next = freshPanel.querySelector(selector);
    if (old && next) old.replaceWith(next);
    else if (old && !next) old.remove();
    else if (!old && next) {
      const anchor = before ? panel.querySelector(before) : null;
      if (anchor) anchor.before(next);
      else panel.append(next);
    }
  };
  // A rename in progress keeps its input; otherwise the name follows the registry.
  if (!panel.querySelector(".modal__title-input")) swap(".modal__title");
  swap(".modal__state");
  // The strip follows the card at the stage the head is at.
  const freshStrip = freshPanel.querySelector<HTMLElement>(".modal__titles .usage");
  const freshCard = freshStrip ? stripCards.get(freshStrip) : undefined;
  if (freshCard) redrawStrip(panel as HTMLElement, freshCard);
  swap(".modal__statusline--head");
  swap(".modal__statusline--foot");
  swap(".modal__banner", ".modal__history");
  // Turns already shown keep their nodes, so their hover and a selection in them.
  const hist = panel.querySelector(".modal__history");
  const freshHist = freshPanel.querySelector(".modal__history");
  if (hist && freshHist) keepEqualChildren(hist, freshHist);
  else swap(".modal__history");
  // The latest reply is patched in place beside the live terminal, which is
  // never replaced: a new element there would remount the terminal.
  const reply = panel.querySelector(".modal__reply");
  const freshReply = freshPanel.querySelector(".modal__reply");
  if (reply && freshReply) morph(reply, freshReply);
  else if (reply) reply.remove();
  else if (freshReply) {
    const liveEl = panel.querySelector(".modal__live");
    if (liveEl) liveEl.before(freshReply);
    else panel.append(freshReply);
  }
  // The pickers arrive with the agent list, after the first paint; a choice
  // waiting for Apply keeps the row it was made in.
  const pending = [...panel.querySelectorAll<HTMLSelectElement>(".modal__tweaks select")].some((s) => s.value !== "");
  if (!pending) swap(".modal__tweaks", ".modal__chips, .modal__composer");
  swap(".modal__chips", ".modal__composer");
  swap(".modal__composer .modal__stop-slot");
  const menu = panel.querySelector<HTMLElement>(".menu");
  const freshMenu = freshPanel.querySelector<HTMLElement>(".menu");
  if (menu && freshMenu && menu.dataset.key !== freshMenu.dataset.key) menu.replaceWith(freshMenu);
  swap(".modal__status");
}

/** True when both lists hold the same turns in the same order, tool results and diffs included. */
export function sameTurns(a: Turn[], b: Turn[]): boolean {
  return a.length === b.length && a.every((t, i) => sameTurn(t, b[i]));
}

function sameTurn(a: Turn, b: Turn): boolean {
  return (
    a.kind === b.kind &&
    a.text === b.text &&
    !!a.notice === !!b.notice &&
    (a.output ?? null) === (b.output ?? null) &&
    (a.outputLines ?? 0) === (b.outputLines ?? 0) &&
    !!a.isError === !!b.isError &&
    (a.added ?? 0) === (b.added ?? 0) &&
    (a.removed ?? 0) === (b.removed ?? 0) &&
    JSON.stringify(a.diff ?? null) === JSON.stringify(b.diff ?? null)
  );
}

/**
 * Wraps an async send so that calls made while one is in flight are
 * dropped. Guards given the same `lock` share it, so a reply and a slash
 * command from one composer never run at once.
 */
export function makeSendGuard(send: (text: string) => Promise<void>, lock: { inFlight: boolean } = { inFlight: false }): (text: string) => Promise<void> {
  return async (text: string) => {
    if (lock.inFlight) return;
    lock.inFlight = true;
    try {
      await send(text);
    } finally {
      lock.inFlight = false;
    }
  };
}

/**
 * `lastFetchAt`: when the history was last requested (ms).
 * `applied`: the number of the newest history read shown (see `loadTurns`).
 * `live`: the live terminal on screen and the element it was mounted in.
 * `fallback`: the timer that reads a working session's history now and then,
 * and `shown`, which does it at once when the page is shown again.
 */
/** A mounted live terminal, with how far its session's replies were fetched. */
type LiveMount = { el: HTMLElement; handle: LiveHandle; after: string | null; fetching: boolean; again?: boolean };

let current: { model: ModalModel; keyHandler: (e: KeyboardEvent) => void; lastFetchAt: number; applied?: number; live?: LiveMount; fallback?: ReturnType<typeof setInterval>; shown?: () => void } | null = null;
/** Numbers each history read, so an older answer never replaces a newer one. */
let historyReads = 0;
let progress: Progress | null = null;
const attachments = makeAttachments();
let unlistenDrop: (() => void) | null = null;

/** The backend's cap on one attachment (`maya_core::attachments::MAX_BYTES`). */
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;

/**
 * The backend's error for a file over the cap, or null. Checked before the
 * file is read: reading it into a number array costs several times its size,
 * enough to take the web view down before the backend could refuse it.
 */
export function attachmentTooLarge(size: number): string | null {
  return size > MAX_ATTACHMENT_BYTES ? "The file is too large (over 20 MB)." : null;
}

/** Saves pasted files through the backend and attaches the saved paths. */
async function attachPasted(files: { name: string; file: File }[]): Promise<void> {
  if (!current) return;
  const me = current;
  for (const { name, file } of files) {
    const tooLarge = attachmentTooLarge(file.size);
    if (tooLarge) {
      if (current === me) setStatus(false, tooLarge);
      return;
    }
    try {
      const bytes = Array.from(new Uint8Array(await file.arrayBuffer()));
      const path = await invoke<string>("save_attachment", { name, bytes });
      attachments.add({ name, path });
    } catch (e) {
      if (current === me) setStatus(false, String(e));
      return;
    }
  }
  if (current === me) paint();
}

function attachDropped(paths: string[]): void {
  if (!current) return;
  for (const p of paths) attachments.add({ name: p.split("/").filter(Boolean).pop() ?? p, path: p });
  paint();
}

async function watchDrops(): Promise<void> {
  if (unlistenDrop) return;
  try {
    unlistenDrop = await getCurrentWebview().onDragDropEvent((ev) => {
      if (ev.payload.type === "drop" && current) attachDropped(ev.payload.paths);
    });
  } catch {
    unlistenDrop = null;
  }
}
let enableTimer: ReturnType<typeof setTimeout> | undefined;

/** Told when the user dismisses the card (×, Escape, the backdrop); not when code closes it. */
let onDismiss: (() => void) | null = null;

export function setOnDismiss(f: (() => void) | null): void {
  onDismiss = f;
}

/** Closes the open session window as its × does, telling the board; does nothing when none is open. */
export function dismissModal(): void {
  if (!current) return;
  closeModal();
  onDismiss?.();
}

/** Share the board's question-progress tracker with the modal. */
export function setProgress(p: Progress): void {
  progress = p;
}

/** What fills the bottom of a rendered panel; a change of it redraws the panel. */
function bottomOf(root: HTMLElement): "live" | "menu" | "composer" | null {
  if (root.querySelector(".modal__live")) return "live";
  if (root.querySelector(".menu")) return "menu";
  return root.querySelector(".modal__input") ? "composer" : null;
}

/** The live terminal's code, loaded the first time one opens: xterm.js stays out of the page's bundle and the phone's. */
let liveCode: Promise<typeof import("./live")> | null = null;

/**
 * Mounts a live terminal in `el` once its code has loaded. A handle
 * disposed before then, or an element gone from the page, mounts nothing;
 * a focus asked for meanwhile is given once it mounts, and replies given
 * meanwhile reach it then.
 */
export function mountLater(el: HTMLElement, target: LiveTarget, opts: LiveOptions): LiveHandle {
  let handle: LiveHandle | null = null;
  let disposed = false;
  let focus = false;
  let early: Reply[] = [];
  liveCode ??= import("./live");
  liveCode
    .then(({ mountLive }) => {
      if (disposed || !el.isConnected) return;
      handle = mountLive(el, target, opts);
      if (early.length) handle.addReplies(early);
      early = [];
      if (focus) handle.focus();
    })
    .catch((e) => {
      // The next terminal tries to load it again.
      liveCode = null;
      if (!disposed) el.textContent = `Could not load the terminal: ${String(e)}`;
    });
  return {
    dispose() {
      disposed = true;
      handle?.dispose();
    },
    focus() {
      if (handle) handle.focus();
      else focus = true;
    },
    press(key) {
      handle?.press(key);
    },
    addReplies(replies) {
      if (handle) handle.addReplies(replies);
      else if (opts.format && !disposed) early.push(...replies);
    },
    toggleRaw() {
      handle?.toggleRaw();
    },
    formats: opts.format,
  };
}

/**
 * Mounts the live terminal in the panel's `.modal__live` when it has one and
 * no terminal is mounted there yet; disposes one whose element is gone.
 * `focus` gives the terminal the keyboard, as the composer gets it.
 */
function syncLive(host: HTMLElement, focus: boolean): void {
  if (!current) return;
  const el = host.querySelector<HTMLElement>(".modal__live");
  if (current.live && current.live.el !== el) {
    current.live.handle.dispose();
    current.live = undefined;
  }
  const card = current.model.card;
  // A session on another Maya is reached by its id, through the main.
  const target: LiveTarget = card.machine ? { session: card.sessionId, remote: true } : { pid: card.pid };
  if (el && !current.live) {
    const format = card.harness === "claude-code" && formatsTerminalReplies();
    // The session ending closes its window, as a terminal tab closes when its program ends.
    const onEnd = () => {
      if (current?.live?.el === el) dismissModal();
    };
    current.live = { el, handle: mountLater(el, target, { sessionId: card.sessionId, format, onEnd }), after: null, fetching: false };
    void loadReplies(current.live);
  }
  // The phone's Raw key shows only over a terminal that formats.
  const rawButton = host.querySelector<HTMLButtonElement>('.modal__keys [data-key="raw"]');
  if (rawButton) rawButton.hidden = !current.live?.handle.formats;
  if (focus) current.live?.handle.focus();
}

/**
 * Fetches the replies a formatting terminal has not got yet and hands them
 * over. A failed fetch (an older Maya, a timeout, the session gone) changes
 * nothing, so the next one asks from the same place; an answer for a
 * terminal that is no longer the open one is dropped.
 */
async function loadReplies(mount: LiveMount): Promise<void> {
  if (!mount.handle.formats || current?.live !== mount) return;
  // One fetch at a time; a request meanwhile is asked again once it ends, since it may name replies written after the fetch began.
  if (mount.fetching) {
    mount.again = true;
    return;
  }
  const sessionId = current.model.card.sessionId;
  mount.fetching = true;
  try {
    const got = await invoke<Reply[]>("session_replies", { sessionId, after: mount.after });
    if (current?.live !== mount || !Array.isArray(got) || !got.length) return;
    mount.after = got[got.length - 1].id;
    mount.handle.addReplies(got);
  } catch {
    // Nothing changes on screen; the next refresh asks again.
  } finally {
    mount.fetching = false;
    if (mount.again) {
      mount.again = false;
      if (current?.live === mount) void loadReplies(mount);
    }
  }
}

/**
 * Re-renders the open modal. Keeps the draft, keeps the history scroll
 * position unless it was at the bottom, and focuses the composer only when
 * asked (opening, or after a send), so a background refresh never steals
 * focus or a text selection.
 */
function paint(opts: { focusInput: boolean } = { focusInput: false }): void {
  const host = document.getElementById("modal-host");
  if (!host || !current) return;
  const m = current.model;
  const ta = host.querySelector<HTMLTextAreaElement>(".modal__input");
  if (ta) m.draft = ta.value;
  const oldHist = host.querySelector(".modal__history");
  const wasAtBottom = !oldHist || oldHist.scrollTop + oldHist.clientHeight >= oldHist.scrollHeight - 8;
  const oldScroll = oldHist?.scrollTop ?? 0;

  m.next = progress?.next(m.card) ?? 0;
  m.attachments = attachments.list();
  m.theme = theme;
  m.replyFolded = replyFolded;
  const fresh = renderModal(m, {
    onToggleTheme: () => void toggleTheme(),
    onSend: (text) => void guardedSend(text),
    onTerminal: () => void pending.run(`viewer-terminal:${m.card.sessionId}`, () => invoke("focus_session", { pid: m.card.pid })).catch((e) => setStatus(false, String(e))),
    onClose: dismissModal,
    onPick: (q, pick, el) => void answerPick(q, pick, el),
    onStop: (button) => void stop(button, pendingName(button)),
    onSetOptions: (options) => void setOptions(options, `viewer-apply:${m.card.sessionId}`),
    onCycleMode: () => void cycleMode(),
    onOpenPr: () => void pending.run(`viewer-pr:${m.card.sessionId}`, () => invoke("open_pr", { sessionId: m.card.sessionId })).catch((e) => setStatus(false, String(e))),
    onRename: (name) => void rename(name),
    onCommand: (text) => void guardedCommand(text),
    onCompact: () => void pending.run(`viewer-compact:${m.card.sessionId}`, () => invoke("compact_session", { sessionId: m.card.sessionId }).then(() => true)).then((sent) => sent && setStatus(true, "Sent /compact to the terminal")).catch((e) => setStatus(false, String(e))),
    onOpenLink: (url) => void invoke("open_url", { url }).catch((e) => setStatus(false, String(e))),
    onRemoveAttachment: (path) => {
      attachments.remove(path);
      paint();
    },
    onPasteFiles: (files) => void attachPasted(files),
    onLiveKey: (key) => current?.live?.handle.press(key),
    onToggleReply: toggleReply,
  });
  // Rows and Stop rendered inside the open delay: repaint once it has elapsed.
  const delay = nextEnableDelay([m.card], Date.now());
  if (enableTimer) clearTimeout(enableTimer);
  enableTimer = delay === null ? undefined : setTimeout(() => { enableTimer = undefined; paint(); }, delay + 50);
  // The panel is patched while it keeps its composer, its menu or its live
  // terminal; switching between them redraws it, the draft riding along in the model.
  const existing = host.querySelector<HTMLElement>(".modal");
  const sameBottom = !!existing && bottomOf(existing) !== null && bottomOf(existing) === bottomOf(fresh);
  if (existing && sameBottom) patchModal(existing, fresh);
  else {
    host.replaceChildren(fresh);
    watchPanelSize(host.querySelector<HTMLElement>(".modal__panel"));
  }
  syncLive(host, opts.focusInput);
  pending.apply(host);
  const hist = host.querySelector(".modal__history");
  if (hist) hist.scrollTop = wasAtBottom ? hist.scrollHeight : oldScroll;
  const list = host.querySelector<HTMLElement>(".modal__composer .slash");
  slash = (list && slashMenus.get(list)) ?? null;
  if (opts.focusInput) host.querySelector<HTMLTextAreaElement>(".modal__input")?.focus();
}

/** The pending name of an answer: the Send buttons carry it; a row has no button, but the name still guards a second pick. */
function pickName(card: Card, questionIndex: number, pick: Pick): string {
  if (pick.kind === "options") return `viewer-pick-ticks:${card.sessionId}:${questionIndex}`;
  const which = pick.kind === "option" ? String(pick.index) : pick.kind;
  return `viewer-pick:${card.sessionId}:${questionIndex}:${which}`;
}

async function answerPick(questionIndex: number, pick: Pick, el: HTMLElement): Promise<void> {
  if (!current) return;
  const me = current;
  const { card } = me.model;
  try {
    const outcome = await pending.run(pickName(card, questionIndex, pick), () => answerGuard.pick(card, questionIndex, pick, el));
    if (current !== me || outcome === undefined || outcome === "dropped") return;
    sessionTicks.clear(card);
    // Chat about this sets the whole ask aside; any other pick answers this question.
    if (pick.kind === "chat") progress?.finish(card);
    else progress?.advance(card);
    me.model.status = { ok: true, text: pick.kind === "chat" ? "Sent Chat about this to the terminal" : "Answer sent to the terminal" };
    paint();
  } catch (e) {
    if (current === me) setStatus(false, String(e));
  }
}

async function stop(button: HTMLButtonElement, name?: string): Promise<void> {
  if (!current) return;
  const me = current;
  try {
    const outcome = await pending.run(name, () => stopGuard.stop(me.model.card, button));
    if (current === me && outcome === "sent") setStatus(true, "Sent Stop to the session");
  } catch (e) {
    if (current === me) setStatus(false, String(e));
  }
}

/** Sends each option in turn under the one name of the Apply button, so a second click waits. */
async function setOptions(options: ["model" | "effort", string][], name: string): Promise<void> {
  if (!current) return;
  const me = current;
  await pending.run(name, async () => {
    for (const [setting, value] of options) {
      try {
        await invoke("set_session_option", { sessionId: me.model.card.sessionId, setting, value });
        if (current === me) setStatus(true, `Sent /${setting} ${value} to the terminal`);
      } catch (e) {
        if (current === me) setStatus(false, String(e));
      }
    }
  });
}

async function rename(name: string): Promise<void> {
  if (!current) return;
  const me = current;
  const hold = { name, until: Date.now() + RENAME_HOLD_MS };
  me.model.renamedTo = hold;
  paint();
  const expiry = setTimeout(() => {
    if (me.model.renamedTo !== hold) return;
    delete me.model.renamedTo;
    if (current === me) paint();
  }, RENAME_HOLD_MS);
  try {
    await invoke("rename_session", { sessionId: me.model.card.sessionId, name });
    if (current === me) setStatus(true, `Renamed to ${name}. The board will catch up shortly.`);
  } catch (e) {
    clearTimeout(expiry);
    if (me.model.renamedTo === hold) {
      delete me.model.renamedTo;
      if (current === me) paint();
    }
    if (current === me) setStatus(false, String(e));
  }
}

async function cycleMode(): Promise<void> {
  if (!current) return;
  const me = current;
  try {
    const sent = await pending.run(`viewer-mode:${me.model.card.sessionId}`, () => invoke("cycle_session_mode", { sessionId: me.model.card.sessionId }).then(() => true));
    if (sent && current === me) setStatus(true, "Sent Shift+Tab to the terminal; check which mode it shows now");
  } catch (e) {
    if (current === me) setStatus(false, String(e));
  }
}

/** Where the fold of the latest reply over the live terminal is kept: "folded" or "open". */
export const REPLY_PANEL_KEY = "maya.replyPanel";

function loadReplyFolded(): boolean {
  try {
    return localStorage.getItem(REPLY_PANEL_KEY) === "folded";
  } catch {
    return false;
  }
}

/** Whether the latest reply is folded; open unless this Maya last folded it. */
let replyFolded = loadReplyFolded();

/** Folds or unfolds the latest reply, remembers it, and repaints the open panel. */
function toggleReply(): void {
  replyFolded = !replyFolded;
  try {
    localStorage.setItem(REPLY_PANEL_KEY, replyFolded ? "folded" : "open");
  } catch {
    // Storage may be off; the fold then lasts until Maya restarts.
  }
  paint();
}

/** The header toggle: the open panel switches at once; a failed save puts it back. */
async function toggleTheme(): Promise<void> {
  const before = theme;
  const next: ViewerTheme = before === "terminal" ? "chat" : "terminal";
  setViewerTheme(next);
  try {
    await saveViewerTheme(next);
  } catch (e) {
    setViewerTheme(before);
    setStatus(false, String(e));
  }
}

/** The status line after a reply, by how it reached the session. */
export function replyStatus(route: "typed" | "inbox" | null): { ok: boolean; text: string; warn?: boolean } {
  if (route === "typed") return { ok: true, text: "Sent as you" };
  if (route === "inbox") return { ok: true, warn: true, text: "Sent as a message from another session: it can't approve anything" };
  return { ok: true, text: "Delivered" };
}

function setStatus(ok: boolean, text: string): void {
  if (!current) return;
  current.model.status = { ok, text };
  paint();
}

/** One lock for the composer: a reply and a command both clear it, so only one may be in flight. */
const composerLock = { inFlight: false };

const guardedSend = makeSendGuard(async (text: string) => {
  if (!current) return;
  const me = current;
  const { card } = me.model;
  try {
    const sent = await pending.run(`viewer-send:${card.sessionId}`, () => invoke<"typed" | "inbox" | null>("send_reply", { sessionId: card.sessionId, text, attachments: me.model.attachments?.map((a) => a.path) ?? [] }).then((route) => ({ route })));
    if (!sent) return;
    const route = sent.route;
    drafts.delete(card.sessionId);
    // Closed, or another session opened, while it went: that window's composer is not this one.
    if (current !== me) return;
    const ta = document.getElementById("modal-host")?.querySelector<HTMLTextAreaElement>(".modal__input");
    if (ta) ta.value = "";
    // Clearing the box fires no input event: the list would stay over it.
    slash?.close();
    current.model.draft = "";
    attachments.clear();
    current.model.status = replyStatus(route ?? null);
    await loadTurns({ force: true, focusInput: true });
  } catch (e) {
    if (current === me) setStatus(false, String(e));
  }
}, composerLock);

/** Types a /command or !shell line into the terminal; attachments have nowhere to go with it. */
const guardedCommand = makeSendGuard(async (text: string) => {
  if (!current) return;
  const me = current;
  const { card } = me.model;
  if (attachments.list().length > 0) {
    setStatus(false, "Remove the attachments to send a command; they cannot go with it.");
    return;
  }
  try {
    const sent = await pending.run(`viewer-send:${card.sessionId}`, () => invoke("send_slash_command", { sessionId: card.sessionId, text }).then(() => true));
    if (!sent) return;
    drafts.delete(card.sessionId);
    if (current !== me) return;
    const ta = document.getElementById("modal-host")?.querySelector<HTMLTextAreaElement>(".modal__input");
    if (ta) ta.value = "";
    slash?.close();
    me.model.draft = "";
    me.model.status = { ok: true, text: `Sent ${text} to the terminal` };
    await loadTurns({ force: true, focusInput: true });
  } catch (e) {
    if (current === me) setStatus(false, String(e));
  }
}, composerLock);

/**
 * Fetches history; repaints only when something visible changed (or
 * `force`). The live terminal reads it too, for the latest reply over it.
 */
async function loadTurns(opts: { force?: boolean; focusInput?: boolean } = {}): Promise<void> {
  if (!current) return;
  const { card } = current.model;
  current.lastFetchAt = Date.now();
  if (current.live) void loadReplies(current.live);
  const read = ++historyReads;
  let turns: Turn[];
  let failed = false;
  try {
    turns = await invoke<Turn[]>("session_history", { sessionId: card.sessionId });
  } catch (e) {
    failed = true;
    // The live look's reply panel keeps the last good reply through a failed read.
    turns = isLive(card, current.model.theme) ? current.model.turns : [];
    current.model.status = { ok: false, text: String(e) };
    opts = { ...opts, force: true };
  }
  if (!current || current.model.card.sessionId !== card.sessionId) return;
  // Two reads can be in flight (an update's and the fallback's); one that
  // answers after a newer one was shown is older than what is on screen.
  if (read < (current.applied ?? 0)) {
    if (opts.force) paint({ focusInput: opts.focusInput ?? false });
    return;
  }
  current.applied = read;
  if (!failed) {
    // A reply that is new may name a file again, changed: ask for its images afresh. The first read has nothing stale.
    if (!current.model.historyLoading) forgetNewImages(current.model.turns, turns, card.sessionId);
    current.model.historyLoading = false;
  }
  const changed = !sameTurns(current.model.turns, turns);
  current.model.turns = turns;
  if (changed || opts.force) paint({ focusInput: opts.focusInput ?? false });
}

/** Forgets the images of each agent turn in `next` that `prev` did not hold. */
function forgetNewImages(prev: Turn[], next: Turn[], sessionId: string): void {
  for (const t of next) {
    if ((t.kind !== "assistant" && t.kind !== "peer") || t.notice) continue;
    if (prev.some((p) => p.kind === t.kind && p.text === t.text)) continue;
    forgetImages({ kind: "session", sessionId }, imageLinks(t.text));
  }
}

/** The slash menu each rendered composer built, found again from its list element. */
const slashMenus = new WeakMap<HTMLElement, SlashMenu>();
/** The open window's slash menu: the one in the composer on screen, which a repaint may keep. */
let slash: SlashMenu | null = null;

/** Sets the open window's command list on its model and on the list on screen. */
function setCommands(me: NonNullable<typeof current>, list: CommandInfo[]): void {
  if (current !== me) return;
  me.model.commands = list;
  slash?.setCommands(list);
}

/**
 * Fills the window's command list: the one remembered for this folder at
 * once, else the agent's built-ins (on the phone) and then the machine's
 * shared list for the agent, then the session's own list, which replaces
 * them and is remembered. Errors leave the list as it is.
 */
function loadCommands(me: NonNullable<typeof current>): void {
  const { card } = me.model;
  if (!capabilitiesOf(card.harness).slashLines) return;
  const key = commandsKey(card);
  const cached = cachedCommands(key);
  let answered = false;
  let listed = false;
  const mine = (all: AgentCommands[]) => all.find((a) => a.harness === card.harness)?.commands;
  if (cached) setCommands(me, cached);
  else {
    if (composer.builtinCommands) {
      void invoke<AgentCommands[]>("builtin_commands")
        .then((all) => {
          const list = mine(all);
          if (list && !answered && !listed) setCommands(me, list);
        })
        .catch(() => undefined);
    }
    void invoke<AgentCommands[]>("list_commands", { machine: card.machine ?? "" })
      .then((all) => {
        const list = mine(all);
        listed = true;
        if (list && !answered) setCommands(me, list);
      })
      .catch(() => undefined);
  }
  void invoke<CommandInfo[]>("session_commands", { sessionId: card.sessionId })
    .then((list) => {
      answered = true;
      // Right for its own folder even when its window has closed.
      rememberCommands(key, list);
      setCommands(me, list);
    })
    .catch(() => undefined);
}

/** Each session's unsent message, kept while its window is closed. */
const drafts = new Map<string, string>();

export async function openModal(card: Card): Promise<void> {
  closeModal();
  resetToolUi();
  const keyHandler = (e: KeyboardEvent) => {
    // Escape in the live terminal is the program's.
    if (e.key === "Escape" && !(e.target instanceof Element && e.target.closest(".modal__live"))) dismissModal();
  };
  current = { model: { card, turns: [], status: null, draft: drafts.get(card.sessionId) ?? "", historyLoading: true }, keyHandler, lastFetchAt: 0 };
  const me = current;
  // Not while the page is hidden (the phone's app in the background): each
  // read would be a round trip to the main. Shown again, one read if due.
  const fallback = () => {
    if (current === me && !document.hidden && historyFallbackDue(me.model.card, me.lastFetchAt, Date.now())) void loadTurns();
  };
  me.fallback = setInterval(fallback, HISTORY_FALLBACK_TICK_MS);
  me.shown = fallback;
  document.addEventListener("visibilitychange", fallback);
  attachments.clear();
  document.addEventListener("keydown", keyHandler);
  void watchDrops();
  paint({ focusInput: true });
  loadCommands(current);
  // A window opening on stale account limits has them read again.
  void invoke("nudge_limits", { sessionId: card.sessionId }).catch(() => undefined);
  if (card.harness !== "claude-code") {
    void invoke<{ agents: AgentInfo[] }>("list_agents", { machine: card.machine ?? "" })
      .then((r) => {
        if (current !== me) return;
        me.model.agent = r.agents.find((a) => a.harness === card.harness);
        paint();
      })
      .catch(() => undefined);
  }
  await loadTurns({ force: true, focusInput: true });
}

/**
 * The viewer of a Native session that has no card yet: the folder it runs
 * in and its live terminal, without a card's controls.
 */
export function renderTermViewer(dir: string, onClose: () => void): HTMLElement {
  const root = el("div", "modal modal--terminal");
  const backdrop = el("div", "modal__backdrop");
  const panel = el("section", "modal__panel");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-modal", "true");
  const resizing = makeResizable(root, panel);
  backdrop.addEventListener("click", () => {
    if (!resizing(Date.now())) onClose();
  });
  const head = el("header", "modal__head");
  const titles = el("div", "modal__titles");
  titles.append(el("h2", "modal__title", folderName(dir)));
  const close = el("button", "modal__close", "×");
  close.type = "button";
  close.dataset.action = "close";
  close.setAttribute("aria-label", "Close");
  close.addEventListener("click", () => onClose());
  head.append(titles, close);
  panel.append(head, el("div", "modal__live"));
  root.append(backdrop, panel);
  return root;
}

/** The open viewer of a Native terminal with no card, if any. */
let bare: { handle: LiveHandle; keyHandler: (e: KeyboardEvent) => void } | null = null;

/**
 * Opens the live terminal `term` of a session just started in `dir`, before
 * its card shows. Any open viewer closes first; opening a card closes this one,
 * and so does the session ending.
 */
export function openTermViewer(term: number, dir: string): void {
  closeModal();
  const host = document.getElementById("modal-host");
  if (!host) return;
  host.replaceChildren(renderTermViewer(dir, closeModal));
  watchPanelSize(host.querySelector<HTMLElement>(".modal__panel"));
  const keyHandler = (e: KeyboardEvent) => {
    // Escape in the live terminal is the program's.
    if (e.key === "Escape" && !(e.target instanceof Element && e.target.closest(".modal__live"))) closeModal();
  };
  document.addEventListener("keydown", keyHandler);
  // A session just started has no card yet, so no harness: its terminal never formats.
  // It ending closes the viewer; the toast for a session that ended unseen shows its last lines.
  const onEnd = () => {
    if (bare?.handle === handle) closeModal();
  };
  const handle = mountLater(host.querySelector<HTMLElement>(".modal__live")!, { term }, { format: false, onEnd });
  bare = { handle, keyHandler };
  handle.focus();
}

/** Told when no session window is open any more (see `onSessionWindowClosed`). */
const closedListeners: (() => void)[] = [];

/** True while a session's window, or the viewer of a Native terminal, is open over the board. */
export function sessionWindowOpen(): boolean {
  return !!current || !!bare;
}

/**
 * Calls `cb` whenever the last session window closes, by whatever means. A
 * window that gives way to another one (a click on a banner while one is
 * open) is no close: the board is still covered.
 */
export function onSessionWindowClosed(cb: () => void): void {
  closedListeners.push(cb);
}

export function closeModal(): void {
  if (current || bare) {
    queueMicrotask(() => {
      if (!sessionWindowOpen()) for (const cb of closedListeners) cb();
    });
  }
  if (bare) {
    document.removeEventListener("keydown", bare.keyHandler);
    watchPanelSize(null);
    bare.handle.dispose();
    bare = null;
    document.getElementById("modal-host")?.replaceChildren();
  }
  if (!current) return;
  if (enableTimer) clearTimeout(enableTimer);
  enableTimer = undefined;
  if (current.fallback) clearInterval(current.fallback);
  if (current.shown) document.removeEventListener("visibilitychange", current.shown);
  document.removeEventListener("keydown", current.keyHandler);
  watchPanelSize(null);
  current.live?.handle.dispose();
  // The composer holds the latest words; while the menu stands in for it, the model does.
  const ta = document.getElementById("modal-host")?.querySelector<HTMLTextAreaElement>(".modal__input");
  const draft = ta ? ta.value : current.model.draft;
  if (draft.trim()) drafts.set(current.model.card.sessionId, draft);
  else drafts.delete(current.model.card.sessionId);
  current = null;
  slash = null;
  attachments.clear();
  document.getElementById("modal-host")?.replaceChildren();
}

/** How often a working remote card's history is refetched when nothing on the card moved. */
export const REMOTE_WORKING_REFETCH_MS = 3_000;

/**
 * How long a working session's history goes unread at most. A tool result
 * grows the transcript without moving anything on the card, and no board
 * update comes for it; this catches it.
 */
export const HISTORY_FALLBACK_MS = 3_000;
/** How often the open window checks whether that time has passed. */
const HISTORY_FALLBACK_TICK_MS = 500;

/**
 * Whether the open window reads a working session's history now, because it
 * went unread for `HISTORY_FALLBACK_MS`. Not from a machine that stopped
 * reporting: the read would only fail.
 */
export function historyFallbackDue(card: Card, lastFetchAt: number, now: number): boolean {
  return card.state === "working" && !card.stale && now - lastFetchAt >= HISTORY_FALLBACK_MS;
}

/** Moves the open panel's working line on to `nowMs` without a repaint. */
function tickWorking(nowMs: number): void {
  if (!current) return;
  const line = document.querySelector<HTMLElement>("#modal-host .modal__working");
  const text = workingText(current.model.card, nowMs);
  if (line && text) line.textContent = text;
}

/**
 * Whether a board refresh should refetch the open card's history: when its
 * state, state time or snippet moved, or its transcript did. A card that
 * says how long its transcript is is read again only once that moved (on
 * the phone every update was a round trip to the main for nothing). Without
 * it, a local card is a cheap file read, so always; a remote card's is a
 * round trip to its assistant (pushed about once a second while it works),
 * so while it works (tool calls move nothing on it) once
 * `REMOTE_WORKING_REFETCH_MS` passed since `lastFetchAt`.
 */
export function historyRefetchDue(before: Card, fresh: Card, lastFetchAt: number, now: number): boolean {
  if (fresh.state !== before.state || fresh.stateSince !== before.stateSince || fresh.snippet !== before.snippet) return true;
  if (typeof fresh.transcriptSize === "number") return fresh.transcriptSize !== before.transcriptSize;
  if (!fresh.machine) return true;
  return fresh.state === "working" && now - lastFetchAt >= REMOTE_WORKING_REFETCH_MS;
}

/** Called on every board refresh: keeps the open modal's card and history current. */
export function refreshModal(cards: Card[]): void {
  if (!current) return;
  const id = current.model.card.sessionId;
  const fresh = cards.find((c) => c.sessionId === id);
  if (!fresh) {
    setStatus(false, "Session is no longer running.");
    return;
  }
  const stateChanged =
    fresh.state !== current.model.card.state || fresh.stateSince !== current.model.card.stateSince || fresh.hasInbox !== current.model.card.hasInbox;
  const refetch = historyRefetchDue(current.model.card, fresh, current.lastFetchAt, Date.now());
  const shown = current.model.renamedTo?.name ?? current.model.card.name;
  current.model.card = fresh;
  const hold = current.model.renamedTo;
  if (hold && (fresh.name === hold.name || Date.now() >= hold.until)) delete current.model.renamedTo;
  const nameChanged = (current.model.renamedTo?.name ?? fresh.name) !== shown;
  tickWorking(Date.now());
  // Limits, cost and the recorded status line move without a repaint: an idle session's window still shows them.
  const root = document.querySelector<HTMLElement>("#modal-host .modal");
  if (root) {
    redrawStrip(root, fresh);
    redrawFoot(root, fresh);
  }
  if (refetch) void loadTurns({ force: stateChanged });
  else if (stateChanged || nameChanged) paint();
  if (refetch && nameChanged) paint();
}
