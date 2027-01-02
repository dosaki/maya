import DOMPurify from "dompurify";
import styles from "./styles.css?raw";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
type LiveOpts = { sessionId?: string; format: boolean; onEnd?: () => void };
const live = vi.hoisted(() => ({ mounts: [] as { host: HTMLElement; pid?: number; term?: number; session?: string; remote?: boolean; opts: LiveOpts; formats: boolean; dispose: ReturnType<typeof vi.fn>; focus: ReturnType<typeof vi.fn>; press: ReturnType<typeof vi.fn>; addReplies: ReturnType<typeof vi.fn>; toggleRaw: ReturnType<typeof vi.fn> }[] }));
vi.mock("./live", () => ({
  mountLive: (host: HTMLElement, target: { pid?: number; term?: number; session?: string; remote?: boolean }, opts: LiveOpts) => {
    const m = { host, pid: target.pid, term: target.term, session: target.session, remote: target.remote, opts, formats: opts?.format ?? false, dispose: vi.fn(), focus: vi.fn(), press: vi.fn(), addReplies: vi.fn(), toggleRaw: vi.fn() };
    live.mounts.push(m);
    return m;
  },
}));

import { MAX_ATTACHMENT_BYTES, PANEL_SIZE_KEY, lastReply, mountLater, onSessionWindowClosed, openTermViewer, sessionWindowOpen, setOnDismiss, renderTermViewer, RESIZE_CLICK_GRACE_MS, anchorPanel, applyStage, attachmentTooLarge, closeModal, cursorFor, draggedPanelSize, edgeDrag, edgesAt, fitAnchoredPanel, fitPosition, HISTORY_FALLBACK_MS, historyFallbackDue, historyRefetchDue, isLive, isTerminalCommand, openModal, parsePanelSize, patchModal, refreshModal, renderModal, replyStatus, setComposerOptions, setPanelResizable, setViewerTheme, statusLine, workingFor } from "./modal";
import { comboLabel, defaultKeys, setEnterAddsLine, setKeyBindings } from "./keys";
import type { Card, Turn } from "./types";

/** One rule of styles.css: the at-rules it sits in, its selectors and its declarations. */
interface CssRule {
  at: string;
  selectors: string[];
  decls: Record<string, string>;
}

const squash = (text: string) => text.replace(/\s+/g, " ").trim();

/** `list` split at its top-level commas: a comma inside :is(…) stays. */
function topLevel(list: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let from = 0;
  for (let i = 0; i < list.length; i++) {
    if (list[i] === "(") depth++;
    else if (list[i] === ")") depth--;
    else if (list[i] === "," && depth === 0) {
      parts.push(list.slice(from, i));
      from = i + 1;
    }
  }
  return [...parts, list.slice(from)].map(squash).filter(Boolean);
}

/** Every rule in `css`, in order, comments left out. */
function cssRules(css: string): CssRule[] {
  const text = css.replace(/\/\*[\s\S]*?\*\//g, "");
  const rules: CssRule[] = [];
  const at: string[] = [];
  let from = 0;
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "}") {
      at.pop();
      from = i + 1;
    } else if (text[i] === "{") {
      const prelude = squash(text.slice(from, i));
      const close = text.indexOf("}", i);
      const open = text.indexOf("{", i + 1);
      // An at-rule holding rules of its own (@media): the rules inside count as in it.
      if (prelude.startsWith("@") && open !== -1 && open < close) {
        at.push(prelude);
        from = i + 1;
        continue;
      }
      const decls: Record<string, string> = {};
      for (const d of text.slice(i + 1, close).split(";")) {
        const colon = d.indexOf(":");
        if (colon > 0) decls[squash(d.slice(0, colon))] = squash(d.slice(colon + 1));
      }
      rules.push({ at: at.join(" "), selectors: topLevel(prelude), decls });
      i = close;
      from = close + 1;
    }
  }
  return rules;
}

const RULES = cssRules(styles);

/**
 * What styles.css declares for `selector` outside any at-rule, every rule
 * naming it merged in order, so a test checks values and not how the file
 * is laid out.
 */
function css(selector: string): Record<string, string> {
  const found = RULES.filter((r) => !r.at && r.selectors.includes(squash(selector)));
  if (!found.length) throw new Error(`styles.css has no "${selector}" rule`);
  return Object.assign({}, ...found.map((r) => r.decls));
}

const base: Card = { sessionId: "s", pid: 1, name: "eye-1", cwd: "/x/dev/eye", state: "idle", stateSince: 0, snippet: "", awaiting: null, hasInbox: true, harness: "claude-code", pr: null, context: null };
const asking: Card = { ...base, state: "awaiting", stateSince: 5000,
  awaiting: { kind: "question", detail: "Q?", questions: [{ question: "Q?", header: "H", multiSelect: false, options: [{ label: "A", description: "desc a" }], own: { label: "Type something", row: 1 }, chatRow: 2 }] } };
const turns: Turn[] = [{ kind: "user", text: "hi" }, { kind: "assistant", text: "hello" }, { kind: "tool", text: "Bash: ls" }, { kind: "peer", text: "from eye" }];
const handlers = () => ({ onSend: vi.fn(), onTerminal: vi.fn(), onClose: vi.fn(), onPick: vi.fn(), onStop: vi.fn(), onSetOptions: vi.fn(), onCycleMode: vi.fn(), onOpenPr: vi.fn(), onRename: vi.fn(), onCommand: vi.fn(), onCompact: vi.fn(), onOpenLink: vi.fn(), onPasteFiles: vi.fn() });

describe("historyRefetchDue", () => {
  it("always refetches a local card, and a remote one only when its state, state time or snippet moved", () => {
    const due = (before: Card, fresh: Card) => historyRefetchDue(before, fresh, 0, 1_000);
    expect(due(base, { ...base })).toBe(true);
    const remote = { ...base, machine: "laptop" };
    expect(due(remote, { ...remote })).toBe(false);
    expect(due(remote, { ...remote, stale: true, context: { used: 1, window: 2, percent: 50 } })).toBe(false);
    expect(due(remote, { ...remote, state: "working" })).toBe(true);
    expect(due(remote, { ...remote, stateSince: 5 })).toBe(true);
    expect(due(remote, { ...remote, snippet: "done" })).toBe(true);
  });

  it("refetches a working remote card every 3 s even when nothing on it moved", () => {
    const working = { ...base, machine: "laptop", state: "working" as const };
    expect(historyRefetchDue(working, { ...working }, 10_000, 12_999)).toBe(false);
    expect(historyRefetchDue(working, { ...working }, 10_000, 13_000)).toBe(true);
    const idle = { ...base, machine: "laptop" };
    expect(historyRefetchDue(idle, { ...idle }, 10_000, 60_000)).toBe(false);
    expect(historyRefetchDue(base, { ...base }, 10_000, 10_001)).toBe(true);
  });
});

describe("a session window over the board", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div>';
    invoke.mockReset();
    invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "session_history" ? [] : null));
  });

  it("says while one is open, and once that it closed, not when another took its place", async () => {
    const closed = vi.fn();
    onSessionWindowClosed(closed);
    expect(sessionWindowOpen()).toBe(false);
    await openModal({ ...base, sessionId: "c1" });
    expect(sessionWindowOpen()).toBe(true);
    await openModal({ ...base, sessionId: "c2" });
    await Promise.resolve();
    expect(closed).not.toHaveBeenCalled();
    closeModal();
    expect(sessionWindowOpen()).toBe(false);
    await Promise.resolve();
    expect(closed).toHaveBeenCalledTimes(1);
    closeModal();
    await Promise.resolve();
    expect(closed).toHaveBeenCalledTimes(1);
    // A Native terminal's viewer covers it too.
    openTermViewer(7, "/x/dev/eye");
    expect(sessionWindowOpen()).toBe(true);
    closeModal();
    await Promise.resolve();
    expect(closed).toHaveBeenCalledTimes(2);
  });

  it("a Native terminal's viewer closes when its session ends, and an earlier viewer's end leaves a newer one open", async () => {
    const flush = () => new Promise((r) => setTimeout(r, 0));
    live.mounts.length = 0;
    openTermViewer(7, "/x/dev/eye");
    await flush();
    const [first] = live.mounts;
    first.opts.onEnd!();
    expect(sessionWindowOpen()).toBe(false);
    expect(first.dispose).toHaveBeenCalledTimes(1);

    openTermViewer(8, "/x/dev/eye");
    await flush();
    first.opts.onEnd!();
    expect(sessionWindowOpen()).toBe(true);
    closeModal();
  });
});

describe("repainting a history", () => {
  afterEach(() => vi.restoreAllMocks());

  it("parses the markdown of new turns only, and patches in only what changed", () => {
    const sanitize = vi.spyOn(DOMPurify, "sanitize");
    const id = Math.random();
    const said: Turn[] = Array.from({ length: 20 }, (_, i) => ({ kind: i % 2 ? "assistant" : "user", text: `**turn ${i}** of ${id}` }) as Turn);
    const root = renderModal({ card: base, turns: said, status: null, draft: "" }, handlers());
    expect(sanitize).toHaveBeenCalledTimes(20);
    const before = [...root.querySelectorAll(".modal__history > .turn")];
    const more: Turn[] = [...said, { kind: "assistant", text: `**new** of ${id}` }];
    patchModal(root, renderModal({ card: base, turns: more, status: null, draft: "" }, handlers()));
    expect(sanitize).toHaveBeenCalledTimes(21);
    const after = [...root.querySelectorAll(".modal__history > .turn")];
    expect(after).toHaveLength(21);
    // The turns already shown are the same nodes, so a hover or selection in them survives.
    expect(after.slice(0, 20).every((n, i) => n === before[i])).toBe(true);
    expect(after[20].querySelector("strong")?.textContent).toBe("new");
  });
});

describe("reading the open session's history again", () => {
  it("refetches a card that says how long its transcript is only once it moved, or its state, state time or snippet did", () => {
    const sized = { ...base, transcriptSize: 100 };
    const due = (before: Card, fresh: Card) => historyRefetchDue(before, fresh, 0, 60_000);
    expect(due(sized, { ...sized, context: { used: 1, window: 2, percent: 50 }, statusLine: "$1" })).toBe(false);
    expect(due(sized, { ...sized, transcriptSize: 612 })).toBe(true);
    expect(due(sized, { ...sized, state: "working" })).toBe(true);
    expect(due(sized, { ...sized, snippet: "done" })).toBe(true);
    // Read every few seconds while it works, unless its machine stopped reporting.
    expect(historyFallbackDue({ ...sized, state: "working" }, 0, HISTORY_FALLBACK_MS)).toBe(true);
    expect(historyFallbackDue({ ...sized, state: "working" }, 1, HISTORY_FALLBACK_MS)).toBe(false);
    expect(historyFallbackDue({ ...sized, state: "working", machine: "laptop", stale: true }, 0, 60_000)).toBe(false);
    expect(historyFallbackDue(sized, 0, 60_000)).toBe(false);
    // On the phone a session on the main has no machine; its size decides too.
    const working = { ...sized, state: "working" as const };
    expect(due(working, { ...working })).toBe(false);
  });

  describe("while a session works", () => {
    const flush = () => new Promise((r) => setTimeout(r, 0));
    const history = () => invoke.mock.calls.filter((c) => c[0] === "session_history").length;
    const working: Card = { ...base, sessionId: "w1", state: "working", stateSince: 1, transcriptSize: 100 };

    beforeEach(() => {
      vi.useFakeTimers({ toFake: ["setTimeout", "setInterval", "clearTimeout", "clearInterval", "Date"] });
      document.body.innerHTML = '<div id="modal-host"></div>';
      invoke.mockReset();
      invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "session_history" ? turns : null));
    });
    afterEach(() => {
      closeModal();
      vi.useRealTimers();
    });

    it("reads it on an update only when the transcript moved", async () => {
      const opening = openModal(working);
      await vi.advanceTimersByTimeAsync(0);
      await opening;
      expect(history()).toBe(1);
      refreshModal([{ ...working, context: { used: 1, window: 2, percent: 50 } }]);
      await vi.advanceTimersByTimeAsync(0);
      expect(history()).toBe(1);
      refreshModal([{ ...working, transcriptSize: 700 }]);
      await vi.advanceTimersByTimeAsync(0);
      expect(history()).toBe(2);
    });

    it("still reads it every few seconds, for what moved no card", async () => {
      const opening = openModal(working);
      await vi.advanceTimersByTimeAsync(0);
      await opening;
      expect(history()).toBe(1);
      await vi.advanceTimersByTimeAsync(HISTORY_FALLBACK_MS - 100);
      expect(history()).toBe(1);
      await vi.advanceTimersByTimeAsync(200);
      expect(history()).toBe(2);
      // An idle session's history waits for its card to move.
      refreshModal([{ ...working, state: "idle", stateSince: 9 }]);
      await vi.advanceTimersByTimeAsync(0);
      expect(history()).toBe(3);
      await vi.advanceTimersByTimeAsync(HISTORY_FALLBACK_MS * 5);
      expect(history()).toBe(3);
      void flush;
    });

    it("reads nothing while the page is hidden, and once when it is shown again", async () => {
      let hidden = false;
      Object.defineProperty(document, "hidden", { get: () => hidden, configurable: true });
      try {
        const opening = openModal(working);
        await vi.advanceTimersByTimeAsync(0);
        await opening;
        expect(history()).toBe(1);
        hidden = true;
        await vi.advanceTimersByTimeAsync(HISTORY_FALLBACK_MS * 5);
        expect(history()).toBe(1);
        hidden = false;
        document.dispatchEvent(new Event("visibilitychange"));
        await vi.advanceTimersByTimeAsync(0);
        expect(history()).toBe(2);
        await vi.advanceTimersByTimeAsync(HISTORY_FALLBACK_MS - 600);
        expect(history()).toBe(2);
      } finally {
        delete (document as { hidden?: boolean }).hidden;
      }
    });

    it("keeps the newer history when an older read answers after it", async () => {
      const older: Turn[] = [{ kind: "assistant", text: "older" }];
      const newer: Turn[] = [{ kind: "assistant", text: "newer" }];
      const answers: ((t: Turn[]) => void)[] = [];
      invoke.mockImplementation((cmd: string) => (cmd === "session_history" ? new Promise<Turn[]>((r) => answers.push(r)) : Promise.resolve(null)));
      const opening = openModal(working);
      await vi.advanceTimersByTimeAsync(0);
      refreshModal([{ ...working, transcriptSize: 900 }]);
      await vi.advanceTimersByTimeAsync(0);
      expect(answers).toHaveLength(2);
      answers[1](newer);
      await vi.advanceTimersByTimeAsync(0);
      answers[0](older);
      await opening;
      await vi.advanceTimersByTimeAsync(0);
      const shown = () => [...document.querySelectorAll("#modal-host .modal__history .turn__text")].map((n) => n.textContent?.trim());
      expect(shown()).toEqual(["newer"]);
    });

    it("stops reading once the window is closed", async () => {
      const opening = openModal(working);
      await vi.advanceTimersByTimeAsync(0);
      await opening;
      closeModal();
      await vi.advanceTimersByTimeAsync(HISTORY_FALLBACK_MS * 5);
      expect(history()).toBe(1);
    });
  });
});

const rect = (left: number, top: number, width: number, height: number) => ({ left, top, right: left + width, bottom: top + height, width, height, x: left, y: top, toJSON: () => "" }) as DOMRect;

describe("panel size", () => {
  it("keeps a stored size only when it is two numbers at least the minimum", () => {
    expect(parsePanelSize(null)).toBeNull();
    expect(parsePanelSize("nonsense")).toBeNull();
    expect(parsePanelSize(JSON.stringify({ width: 900.4, height: 700.6 }))).toEqual({ width: 900, height: 701 });
    expect(parsePanelSize(JSON.stringify({ width: 100, height: 700 }))).toBeNull();
    expect(parsePanelSize(JSON.stringify({ width: "wide", height: 700 }))).toBeNull();
    expect(parsePanelSize(JSON.stringify({ width: Infinity, height: 700 }))).toBeNull();
  });

  it("reads the dragged size from the panel's inline style, never the rendered one", () => {
    const panel = document.createElement("section");
    expect(draggedPanelSize(panel)).toBeNull();
    panel.style.width = "812px";
    panel.style.height = "640.5px";
    expect(draggedPanelSize(panel)).toEqual({ width: 812, height: 641 });
  });

  it("finds the edges under the pointer in a band just outside and just inside the panel", () => {
    const r = rect(100, 50, 800, 600);
    expect(edgesAt(r, 500, 300)).toBeNull();
    expect(edgesAt(r, 500, 30)).toBeNull();
    expect(edgesAt(r, 96, 300)).toEqual({ left: true, right: false, top: false, bottom: false });
    expect(edgesAt(r, 103, 300)).toEqual({ left: true, right: false, top: false, bottom: false });
    expect(edgesAt(r, 500, 652)).toEqual({ left: false, right: false, top: false, bottom: true });
    expect(edgesAt(r, 903, 653)).toEqual({ left: false, right: true, top: false, bottom: true });
    expect(edgesAt(r, 98, 48)).toEqual({ left: true, right: false, top: true, bottom: false });
    expect(cursorFor({ left: true, right: false, top: false, bottom: false })).toBe("ew-resize");
    expect(cursorFor({ left: false, right: false, top: true, bottom: false })).toBe("ns-resize");
    expect(cursorFor({ left: true, right: false, top: true, bottom: false })).toBe("nwse-resize");
    expect(cursorFor({ left: false, right: true, top: false, bottom: true })).toBe("nwse-resize");
    expect(cursorFor({ left: false, right: true, top: true, bottom: false })).toBe("nesw-resize");
  });

  it("moves only the dragged edges, never below the minimum or past the window", () => {
    const start = { left: 240, top: 110, width: 800, height: 600 };
    const vp = { width: 1280, height: 820 };
    const none = { left: false, right: false, top: false, bottom: false };
    expect(edgeDrag(start, { ...none, left: true }, -40, 99, vp)).toEqual({ left: 200, top: 110, width: 840, height: 600 });
    expect(edgeDrag(start, { ...none, right: true }, 30, 99, vp)).toEqual({ left: 240, top: 110, width: 830, height: 600 });
    expect(edgeDrag(start, { ...none, top: true }, 99, -30, vp)).toEqual({ left: 240, top: 80, width: 800, height: 630 });
    expect(edgeDrag(start, { ...none, bottom: true }, 99, 50, vp)).toEqual({ left: 240, top: 110, width: 800, height: 650 });
    expect(edgeDrag(start, { ...none, left: true, top: true }, -500, -500, vp)).toEqual({ left: 0, top: 0, width: 1040, height: 710 });
    expect(edgeDrag(start, { ...none, left: true, top: true }, 900, 900, vp)).toEqual({ left: 560, top: 350, width: 480, height: 360 });
    expect(edgeDrag(start, { ...none, right: true, bottom: true }, 900, 900, vp)).toEqual({ left: 240, top: 110, width: 1040, height: 710 });
    expect(edgeDrag(start, { ...none, right: true, bottom: true }, -900, -900, vp)).toEqual({ left: 240, top: 110, width: 480, height: 360 });
  });

  it("shows the resize cursor on an edge, drags it with the panel pinned, and does not close on the drag's release", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    const panel = el.querySelector<HTMLElement>(".modal__panel")!;
    el.getBoundingClientRect = () => rect(0, 0, 1280, 820);
    panel.getBoundingClientRect = () => rect(240, 110, 800, 600);
    el.dispatchEvent(new MouseEvent("pointermove", { clientX: 500, clientY: 300, bubbles: true }));
    expect([el.style.cursor, el.classList.contains("modal--edge")]).toEqual(["", false]);
    el.dispatchEvent(new MouseEvent("pointermove", { clientX: 1043, clientY: 300, bubbles: true }));
    expect([el.style.cursor, el.classList.contains("modal--edge")]).toEqual(["ew-resize", true]);
    const now = vi.spyOn(Date, "now").mockReturnValue(10_000);
    Object.assign(window, { innerWidth: 1280, innerHeight: 820 });
    el.dispatchEvent(new MouseEvent("pointerdown", { clientX: 1043, clientY: 300, button: 0, bubbles: true }));
    expect(el.classList.contains("modal--anchored")).toBe(true);
    el.dispatchEvent(new MouseEvent("pointermove", { clientX: 1143, clientY: 350, bubbles: true }));
    expect([panel.style.left, panel.style.top, panel.style.width, panel.style.height]).toEqual(["240px", "110px", "900px", "600px"]);
    el.dispatchEvent(new MouseEvent("pointerup", { clientX: 1143, clientY: 350, bubbles: true }));
    el.querySelector<HTMLElement>(".modal__backdrop")!.click();
    expect(h.onClose).not.toHaveBeenCalled();
    now.mockReturnValue(10_000 + RESIZE_CLICK_GRACE_MS);
    el.querySelector<HTMLElement>(".modal__backdrop")!.click();
    expect(h.onClose).toHaveBeenCalledTimes(1);
    // The release ended the drag: a later move changes nothing.
    el.dispatchEvent(new MouseEvent("pointermove", { clientX: 600, clientY: 400, bubbles: true }));
    expect(panel.style.width).toBe("900px");
    now.mockRestore();
  });

  it("moves a pinned panel back inside a window that shrank, without touching its size", () => {
    expect(fitPosition({ left: 560, top: 300, width: 480, height: 360 }, { width: 800, height: 600 })).toEqual({ left: 312, top: 232 });
    expect(fitPosition({ left: 100, top: 50, width: 480, height: 360 }, { width: 1280, height: 820 })).toEqual({ left: 100, top: 50 });
    expect(fitPosition({ left: 100, top: 50, width: 900, height: 700 }, { width: 800, height: 600 })).toEqual({ left: 0, top: 0 });
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, handlers());
    const panel = el.querySelector<HTMLElement>(".modal__panel")!;
    Object.assign(window, { innerWidth: 800, innerHeight: 600 });
    Object.assign(panel.style, { left: "560px", top: "300px", width: "480px", height: "360px" });
    fitAnchoredPanel(panel);
    expect(panel.style.left).toBe("560px");
    el.classList.add("modal--anchored");
    fitAnchoredPanel(panel);
    expect([panel.style.left, panel.style.top, panel.style.width, panel.style.height, panel.style.maxWidth]).toEqual(["312px", "232px", "480px", "360px", "calc(100vw - 320px)"]);
  });

  it("pins the panel where it is, keeping the first position", () => {
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, handlers());
    const panel = el.querySelector<HTMLElement>(".modal__panel")!;
    el.getBoundingClientRect = () => rect(0, 0, 1280, 820);
    panel.getBoundingClientRect = () => rect(240, 110, 800, 600);
    anchorPanel(el, panel);
    expect([panel.style.left, panel.style.top, panel.style.maxWidth]).toEqual(["240px", "110px", "calc(100vw - 248px)"]);
    panel.getBoundingClientRect = () => rect(300, 200, 700, 500);
    anchorPanel(el, panel);
    expect(panel.style.left).toBe("240px");
  });

  it("opens at the size last dragged to, and at the stylesheet's size when none is stored", () => {
    localStorage.removeItem(PANEL_SIZE_KEY);
    const plain = renderModal({ card: base, turns: [], status: null, draft: "" }, handlers()).querySelector<HTMLElement>(".modal__panel")!;
    expect(plain.style.width).toBe("");
    localStorage.setItem(PANEL_SIZE_KEY, JSON.stringify({ width: 1000, height: 800 }));
    const sized = renderModal({ card: base, turns: [], status: null, draft: "" }, handlers()).querySelector<HTMLElement>(".modal__panel")!;
    expect(sized.style.width).toBe("1000px");
    expect(sized.style.height).toBe("800px");
    localStorage.removeItem(PANEL_SIZE_KEY);
  });

  describe("on the phone, where the panel is a pane filling the space under the top bar", () => {
    afterEach(() => {
      setPanelResizable(true);
      localStorage.removeItem(PANEL_SIZE_KEY);
    });

    it("ignores a size kept from a drag, so the pane grows back when the keyboard goes down", () => {
      // A size kept with the keyboard up held every later session at that
      // height: with the keyboard down it floated mid-screen.
      localStorage.setItem(PANEL_SIZE_KEY, JSON.stringify({ width: 480, height: 472 }));
      setPanelResizable(false);
      for (const root of [renderModal({ card: base, turns: [], status: null, draft: "" }, handlers()), renderTermViewer("/x/dev/eye", () => undefined)]) {
        const panel = root.querySelector<HTMLElement>(".modal__panel")!;
        expect([panel.style.width, panel.style.height]).toEqual(["", ""]);
      }
    });

    it("takes a touch at the screen's edge as a touch, not a resize", () => {
      setPanelResizable(false);
      const el = renderModal({ card: base, turns: [], status: null, draft: "" }, handlers());
      const panel = el.querySelector<HTMLElement>(".modal__panel")!;
      el.getBoundingClientRect = () => rect(0, 46, 412, 434);
      panel.getBoundingClientRect = () => rect(0, 46, 412, 434);
      el.dispatchEvent(new MouseEvent("pointerdown", { clientX: 2, clientY: 300, button: 0, bubbles: true }));
      el.dispatchEvent(new MouseEvent("pointermove", { clientX: 2, clientY: 250, bubbles: true }));
      el.dispatchEvent(new MouseEvent("pointerup", { clientX: 2, clientY: 250, bubbles: true }));
      expect(el.classList.contains("modal--anchored")).toBe(false);
      expect(panel.getAttribute("style")).toBeNull();
    });
  });
});

describe("renderModal", () => {
  it("assistant and peer turns get session images; user turns get none", () => {
    invoke.mockReset();
    invoke.mockImplementation(() => new Promise(() => undefined));
    const said: Turn[] = [{ kind: "user", text: "![u](/u.png)" }, { kind: "assistant", text: "![a](/a.png)" }, { kind: "peer", text: "![p](/p.png)" }];
    const el = renderModal({ card: base, turns: said, status: null, draft: "" }, handlers());
    expect(invoke.mock.calls.filter((c) => c[0] === "session_image")).toEqual([
      ["session_image", { sessionId: "s", path: "/a.png" }],
      ["session_image", { sessionId: "s", path: "/p.png" }],
    ]);
    expect(el.querySelector(".turn--user .md__img--missing")).not.toBeNull();
    expect(el.querySelector(".turn--assistant .md__img--missing")).toBeNull();
  });

  it("shows header, turns with kind classes and a composer", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns, status: null, draft: "" }, h);
    expect(el.querySelector(".modal__title")?.textContent).toBe("eye-1");
    expect(el.querySelector(".modal__project")?.textContent).toBe("eye");
    expect(el.querySelector(".modal__state")?.textContent).toBe("Idle");
    const kinds = [...el.querySelectorAll(".turn")].map((t) => t.className);
    expect(kinds).toEqual(["turn turn--user", "turn turn--assistant", "turn turn--tool", "turn turn--peer"]);
    expect([...el.querySelectorAll(".turn__who")].map((w) => w.textContent)).toEqual(["You", "Claude", "From another session"]);
    expect(el.querySelector("textarea")).not.toBeNull();
    expect(el.querySelector(".modal__banner")).toBeNull();
  });

  it("shows the controls the agent has", () => {
    const h = handlers();
    const codex = renderModal({ card: { ...base, harness: "codex", hasInbox: false, context: { used: 80_000, window: 100_000, percent: 80 } }, turns: [], status: null, draft: "" }, h);
    expect(codex.querySelector("button[data-action=compact]")).not.toBeNull();
    expect(codex.querySelector("select[name=model]")).toBeNull();
    expect(codex.querySelector("button[data-action=cycle-mode]")).toBeNull();
    const grok = renderModal({ card: { ...base, harness: "grok", hasInbox: false }, turns: [], status: null, draft: "", agent: { harness: "grok", models: [{ id: "grok-4.7", label: "grok-4.7", efforts: [] }], efforts: [], modes: [] } }, h);
    expect([...grok.querySelectorAll<HTMLOptionElement>("select[name=model] option")].map((o) => o.value)).toEqual(["", "grok-4.7"]);
    expect(grok.querySelector("select[name=effort]")).toBeNull();
    expect(grok.querySelector("button[data-action=cycle-mode]")).not.toBeNull();
  });

  it("offers an OpenCode card the efforts of its own model", () => {
    const h = handlers();
    const agent = { harness: "opencode" as const, models: [{ id: "opencode/fledge-alpha-free", label: "Fledge", efforts: ["low", "max"] }, { id: "mlx/qwen", label: "Qwen", efforts: [] }], efforts: [], modes: [] };
    const el = renderModal({ card: { ...base, harness: "opencode", hasInbox: false, model: "opencode/fledge-alpha-free" }, turns: [], status: null, draft: "", agent }, h);
    expect([...el.querySelectorAll<HTMLOptionElement>("select[name=effort] option")].map((o) => o.value)).toEqual(["", "low", "max"]);
    const bare = renderModal({ card: { ...base, harness: "opencode", hasInbox: false, model: "mlx/qwen" }, turns: [], status: null, draft: "", agent }, h);
    expect(bare.querySelector("select[name=effort]")).toBeNull();
  });

  it("names OpenCode's mode cycle as the build and plan agents", () => {
    const h = handlers();
    const el = renderModal({ card: { ...base, harness: "opencode", hasInbox: false }, turns: [], status: null, draft: "" }, h);
    const cycle = el.querySelector<HTMLButtonElement>("button[data-action=cycle-mode]")!;
    expect(cycle.title).toContain("build and plan");
    const grok = renderModal({ card: { ...base, harness: "grok", hasInbox: false }, turns: [], status: null, draft: "" }, h);
    expect(grok.querySelector<HTMLButtonElement>("button[data-action=cycle-mode]")!.title).toContain("Shift+Tab");
  });

  it("brings the pickers in on a repaint, but keeps an unapplied choice", () => {
    const h = handlers();
    const grok = { ...base, harness: "grok" as const, hasInbox: false };
    const agent = { harness: "grok" as const, models: [{ id: "grok-4.7", label: "grok-4.7", efforts: [] }], efforts: [], modes: [] };
    // First paint: the agent list has not landed, so only the mode cycle shows.
    const root = renderModal({ card: grok, turns: [], status: null, draft: "" }, h);
    expect(root.querySelector("select[name=model]")).toBeNull();
    patchModal(root, renderModal({ card: grok, turns: [], status: null, draft: "", agent }, h));
    const model = root.querySelector<HTMLSelectElement>("select[name=model]");
    expect(model, "the picker arrives with the agent list").not.toBeNull();
    // A choice waiting for Apply survives a background repaint.
    model!.value = "grok-4.7";
    patchModal(root, renderModal({ card: grok, turns: [], status: null, draft: "", agent }, h));
    expect(root.querySelector<HTMLSelectElement>("select[name=model]")!.value).toBe("grok-4.7");
  });

  it("keeps controls Codex lacks off its session but still lets you type a reply", () => {
    const h = handlers();
    const codex = { ...base, harness: "codex" as const, hasInbox: false, context: { used: 160_000, window: 200_000, percent: 80 } };
    const el = renderModal({ card: codex, turns: [], status: null, draft: "" }, h);
    expect(el.querySelector(".modal__tweaks")).toBeNull();
    expect(el.querySelector("button[data-action=compact]")).not.toBeNull();
    expect(el.querySelector(".usage__meter[data-kind=ctx] .usage__pct")?.textContent).toBe("80%");
    const ta = el.querySelector<HTMLTextAreaElement>("textarea")!;
    expect(ta.placeholder).toContain("typed into its terminal as one line, so /commands run there)");
    expect(ta.placeholder).not.toContain("!shell");
    expect(el.querySelector(".modal__noinbox")).toBeNull();
    ta.value = "carry on";
    el.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
    expect(h.onSend).toHaveBeenCalledWith("carry on");
  });

  it("renames on Enter from the clicked title, and only when the name changed", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    document.body.replaceChildren(el);
    const title = el.querySelector<HTMLElement>(".modal__title")!;
    expect(title.title).toContain("rename");
    title.click();
    const input = el.querySelector<HTMLInputElement>("input.modal__title-input")!;
    expect(input.value).toBe("eye-1");
    expect(document.activeElement).toBe(input);
    input.value = "  eye-1  ";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onRename).not.toHaveBeenCalled();
    expect(el.querySelector(".modal__title")?.textContent).toBe("eye-1");
    el.querySelector<HTMLElement>(".modal__title")!.click();
    const again = el.querySelector<HTMLInputElement>("input.modal__title-input")!;
    again.value = "board work";
    again.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onRename).toHaveBeenCalledWith("board work");
    expect(el.querySelector("input.modal__title-input")).toBeNull();
  });

  it("offers the rename from the title on Codex, Antigravity and Grok sessions too", () => {
    for (const harness of ["codex", "antigravity", "grok"] as const) {
      const h = handlers();
      const el = renderModal({ card: { ...base, harness, hasInbox: false }, turns: [], status: null, draft: "" }, h);
      document.body.replaceChildren(el);
      const title = el.querySelector<HTMLElement>(".modal__title")!;
      expect(title.title).toContain("rename");
      expect(title.tabIndex).toBe(0);
      title.click();
      const input = el.querySelector<HTMLInputElement>("input.modal__title-input")!;
      input.value = "board work";
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      expect(h.onRename).toHaveBeenCalledWith("board work");
    }
  });

  it("cancels the rename on Escape without closing the modal", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    document.body.replaceChildren(el);
    const closeOnEscape = vi.fn((e: KeyboardEvent) => { if (e.key === "Escape") h.onClose(); });
    document.addEventListener("keydown", closeOnEscape);
    el.querySelector<HTMLElement>(".modal__title")!.click();
    const input = el.querySelector<HTMLInputElement>("input.modal__title-input")!;
    input.value = "changed";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    document.removeEventListener("keydown", closeOnEscape);
    expect(h.onClose).not.toHaveBeenCalled();
    expect(h.onRename).not.toHaveBeenCalled();
    expect(el.querySelector(".modal__title")?.textContent).toBe("eye-1");
  });

  it("shows context usage in the header and a Compact button from 75 percent", () => {
    const h = handlers();
    const low = renderModal({ card: { ...base, context: { used: 20_000, window: 200_000, percent: 10 } }, turns: [], status: null, draft: "" }, h);
    expect(low.querySelector(".usage__meter[data-kind=ctx] .usage__pct")?.textContent).toBe("10%");
    expect(low.querySelector("button[data-action=compact]")).toBeNull();
    const high = renderModal({ card: { ...base, context: { used: 160_000, window: 200_000, percent: 80 } }, turns: [], status: null, draft: "" }, h);
    const btn = high.querySelector<HTMLButtonElement>(".modal__head button[data-action=compact]")!;
    btn.click();
    expect(h.onCompact).toHaveBeenCalledTimes(1);
  });

  it("the_header_carries_the_usage_strip_and_no_context_span", () => {
    const h = handlers();
    const card: Card = { ...base, pr: { number: 12, url: "u", state: "open" }, context: { used: 160_000, window: 200_000, percent: 80 }, limits: { account: null, windows: [{ label: "5h", percent: 20, resetsAt: null }], readAt: 0 } };
    const el = renderModal({ card, turns: [], status: null, draft: "" }, h);
    const strip = el.querySelector<HTMLElement>(".modal__titles .usage");
    expect(strip).not.toBeNull();
    expect(el.querySelector(".modal__context")).toBeNull();
    expect(strip!.previousElementSibling?.matches("[data-action=pr]"), "after the PR button").toBe(true);
    expect(strip!.querySelectorAll(".usage__meter")).toHaveLength(2);
    expect(el.querySelector(".modal__head button[data-action=compact]")).not.toBeNull();
    expect(renderModal({ card: { ...base, context: { used: 20_000, window: 200_000, percent: 10 } }, turns: [], status: null, draft: "" }, h).querySelector("button[data-action=compact]")).toBeNull();
  });

  it("the_strip_stage_follows_the_heads_width", () => {
    const card: Card = { ...base, context: { used: 124_000, window: 200_000, percent: 62 }, limits: { account: null, windows: [{ label: "5h", percent: 78, resetsAt: null }], readAt: 0 } };
    const root = renderModal({ card, turns: [], status: null, draft: "" }, handlers());
    const head = root.querySelector<HTMLElement>(".modal__head")!;
    applyStage(root, 1200);
    expect(head.dataset.stage).toBe("wide");
    expect(root.querySelector<HTMLElement>(".usage")!.dataset.stage).toBe("wide");
    applyStage(root, 900);
    expect(head.dataset.stage).toBe("medium");
    expect(root.querySelector(".usage")!.className).toBe("usage usage--medium");
    applyStage(root, 700);
    expect(head.dataset.stage).toBe("narrow");
    expect(root.querySelector(".usage__bar")).toBeNull();
    applyStage(root, 500);
    expect(head.dataset.stage).toBe("chip");
    expect(root.querySelector(".usage__chip")?.textContent).toBe("62% · 78%");
    // A repaint keeps the stage the head is at.
    patchModal(root, renderModal({ card: { ...card, context: { used: 140_000, window: 200_000, percent: 70 } }, turns: [], status: null, draft: "" }, handlers()));
    expect(root.querySelectorAll(".usage")).toHaveLength(1);
    expect(root.querySelector(".usage__chip")?.textContent).toBe("70% · 78%");
  });

  it("hides the header's status line at narrow and chip, and the folder at chip", () => {
    expect(css('.modal__head[data-stage="narrow"] .modal__statusline--head').display).toBe("none");
    expect(css('.modal__head[data-stage="chip"] .modal__statusline--head').display).toBe("none");
    expect(css('.modal__head[data-stage="chip"] .modal__project').display).toBe("none");
    expect(css(".usage")).toMatchObject({ flex: "none", display: "flex" });
  });

  it("keeps every item in the head on one line: the status line gives way first, then the title", () => {
    // Every item of the titles row keeps its width and its line; the strip never shrinks below its meters.
    expect(css(".modal__titles > *")).toMatchObject({ flex: "none", "white-space": "nowrap" });
    expect(css(".usage")).toMatchObject({ flex: "none", display: "flex" });
    expect(css(".modal__project")["white-space"]).toBe("nowrap");
    expect(css(".modal__state")).toMatchObject({ flex: "none", "white-space": "nowrap" });
    // The two that may shrink, the status line far sooner than the title, each ending in an ellipsis.
    const ellipsis = { "min-width": "0", overflow: "hidden", "text-overflow": "ellipsis" };
    expect(css(".modal__titles > .modal__title")).toMatchObject({ flex: "0 1 auto", ...ellipsis });
    expect(css(".modal__titles > .modal__statusline--head")).toMatchObject({ flex: "0 100000 auto", "white-space": "nowrap", ...ellipsis });
    expect(css(".modal__titles")).toMatchObject({ flex: "1", display: "flex", "align-items": "baseline", "min-width": "0" });
    // The rules land on what renderModal draws.
    const el = renderModal({ card: { ...base, model: "claude-opus-5", branch: "feat/x" }, turns: [], status: null, draft: "" }, handlers());
    const titles = el.querySelector(".modal__head > .modal__titles")!;
    for (const sel of [".modal__title", ".modal__project", ".usage", ".modal__statusline--head"]) expect(titles.querySelector(`:scope > ${sel}`), sel).not.toBeNull();
  });

  it("keeps limit bars blue until 75 percent turns them amber, and context bars gold", () => {
    expect(css('.usage__meter[data-kind="limit"] .usage__fill').background).toBe("var(--working)");
    expect(css('.usage__meter[data-band="high"] .usage__fill').background).toBe("var(--awaiting)");
    // No mid-band fill colour: a limit at 50-74% must not look like the context bar.
    expect(RULES.some((r) => r.selectors.some((sel) => /data-band="mid"\][^,]*\.usage__fill/.test(sel)))).toBe(false);
  });

  it("mutes a window whose reset passed, in both looks", () => {
    // Four classes and attributes: above the terminal look's `.modal--terminal .usage__pct` colours.
    expect(css('.usage .usage__meter[data-reset="passed"] .usage__pct')).toMatchObject({ color: "inherit", "font-style": "italic" });
  });

  it("tells the user to reply when the session asked in prose", () => {
    const h = handlers();
    const asked = { ...base, state: "awaiting" as const, awaiting: { kind: "text" as const, detail: "Create it as drafted?", questions: [] } };
    const el = renderModal({ card: asked, turns: [], status: null, draft: "" }, h);
    expect(el.querySelector(".modal__banner")?.textContent).toContain("asked you something");
    expect(el.querySelector(".modal__banner")?.textContent).toContain("Create it as drafted?");
    expect(el.querySelector(".options")).toBeNull();
    expect(el.querySelector("textarea")).not.toBeNull();
  });

  it("shows the harness in the header and a PR button only when a PR is known", () => {
    const h = handlers();
    const none = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    const badge = none.querySelector<HTMLImageElement>("img.modal__harness")!;
    expect(badge.alt).toBe("Claude Code");
    expect(badge.src).toContain("claude-code");
    expect(none.querySelector("button[data-action=pr]")).toBeNull();
    const el = renderModal({ card: { ...base, pr: { number: 12, url: "https://github.com/o/r/pull/12", state: "draft" } }, turns: [], status: null, draft: "" }, h);
    const btn = el.querySelector<HTMLButtonElement>(".modal__head button[data-action=pr]")!;
    expect(btn.textContent).toBe("PR #12");
    expect(btn.title).toContain("draft");
    btn.click();
    expect(h.onOpenPr).toHaveBeenCalledTimes(1);
  });

  it("applies only the model and effort that were changed, then resets the pickers", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    const row = el.querySelector(".modal__tweaks")!;
    expect(row).not.toBeNull();
    const model = row.querySelector<HTMLSelectElement>("select[name=model]")!;
    const effort = row.querySelector<HTMLSelectElement>("select[name=effort]")!;
    expect(model.options[0].textContent).toBe("Model");
    expect(effort.options[0].textContent).toBe("Effort");
    expect([...model.options].map((o) => o.value)).toEqual(["", "fable", "opus", "sonnet", "haiku"]);
    expect([...effort.options].map((o) => o.value)).toEqual(["", "low", "medium", "high", "xhigh", "max"]);
    const apply = row.querySelector<HTMLButtonElement>("button[data-action=apply]")!;
    expect(apply.disabled).toBe(true);
    apply.click();
    expect(h.onSetOptions).not.toHaveBeenCalled();
    effort.value = "xhigh";
    effort.dispatchEvent(new Event("change"));
    expect(apply.disabled).toBe(false);
    apply.click();
    expect(h.onSetOptions).toHaveBeenCalledTimes(1);
    expect(h.onSetOptions).toHaveBeenCalledWith([["effort", "xhigh"]]);
    expect(effort.value).toBe("");
    expect(apply.disabled).toBe(true);
    model.value = "opus";
    effort.value = "low";
    model.dispatchEvent(new Event("change"));
    apply.click();
    expect(h.onSetOptions).toHaveBeenNthCalledWith(2, [["model", "opus"], ["effort", "low"]]);
  });

  it("has a Cycle mode button that sends Shift+Tab", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    const btn = el.querySelector<HTMLButtonElement>("button[data-action=cycle-mode]")!;
    expect(btn.textContent).toContain("mode");
    expect(btn.title).toContain("Shift+Tab");
    btn.click();
    expect(h.onCycleMode).toHaveBeenCalledTimes(1);
  });

  it("offers the tweaks row and the composer when a Claude session has no inbox", () => {
    const el = renderModal({ card: { ...base, hasInbox: false }, turns: [], status: null, draft: "" }, handlers());
    expect(el.querySelector(".modal__tweaks")).not.toBeNull();
    expect(el.querySelector("textarea")).not.toBeNull();
    expect(el.querySelector(".modal__noinbox")).toBeNull();
  });

  it("renders turns as markdown and routes link clicks to the handler without navigating", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [{ kind: "assistant", text: "Done: **all green**. See [the PR](https://github.com/o/r/pull/1)." }, { kind: "tool", text: "Bash: **not** markdown" }], status: null, draft: "" }, h);
    const turns = el.querySelectorAll(".turn__text");
    expect(turns[0].querySelector("strong")?.textContent).toBe("all green");
    expect(turns[1].querySelector("strong")).toBeNull();
    const link = turns[0].querySelector<HTMLAnchorElement>("a")!;
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    link.dispatchEvent(ev);
    expect(h.onOpenLink).toHaveBeenCalledWith("https://github.com/o/r/pull/1");
    expect(ev.defaultPrevented).toBe(true);
  });

  it("sends the composed message with attachment lines and clears the chips", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "", attachments: [{ name: "shot.png", path: "/a/shot.png" }] }, h);
    expect(el.querySelector(".modal__chips .chip__name")?.textContent).toBe("shot.png");
    const ta = el.querySelector<HTMLTextAreaElement>("textarea")!;
    ta.value = "see this";
    el.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
    expect(h.onSend).toHaveBeenCalledWith("see this\n\nAttached file: /a/shot.png");
    // Attachments alone are enough to send.
    const only = renderModal({ card: base, turns: [], status: null, draft: "", attachments: [{ name: "a.png", path: "/a.png" }] }, h);
    only.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
    expect(h.onSend).toHaveBeenLastCalledWith("Attached file: /a.png");
  });

  it("sends a file attached after the composer was drawn, since a repaint keeps the composer", () => {
    const h = handlers();
    const m: Parameters<typeof renderModal>[0] = { card: base, turns: [], status: null, draft: "" };
    const root = renderModal(m, h);
    m.attachments = [{ name: "shot.png", path: "/a/shot.png" }];
    patchModal(root, renderModal(m, h));
    expect(root.querySelector(".modal__chips .chip__name")?.textContent).toBe("shot.png");
    root.querySelector<HTMLTextAreaElement>("textarea")!.value = "see this";
    root.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
    expect(h.onSend).toHaveBeenCalledWith("see this\n\nAttached file: /a/shot.png");
  });

  it("sends trimmed text on button click and on Enter, never blank", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    const ta = el.querySelector<HTMLTextAreaElement>("textarea")!;
    ta.value = "   ";
    el.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
    expect(h.onSend).not.toHaveBeenCalled();
    ta.value = "  reply please  ";
    ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onSend).toHaveBeenCalledWith("reply please");
  });

  it("sends and adds lines with the keys chosen in Settings, and names the send key in the hint", () => {
    setKeyBindings({ send: ["Meta+Enter"], newLine: ["Enter"] });
    try {
      const h = handlers();
      const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
      const ta = el.querySelector<HTMLTextAreaElement>("textarea")!;
      expect(ta.placeholder).toContain(`(${comboLabel("Meta+Enter")} to send`);
      ta.value = "two";
      ta.setSelectionRange(0, 0);
      ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      expect(h.onSend).not.toHaveBeenCalled();
      expect(ta.value).toBe("\ntwo");
      ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", metaKey: true, bubbles: true, cancelable: true }));
      expect(h.onSend).toHaveBeenCalledWith("two");
    } finally {
      setKeyBindings(defaultKeys());
    }
  });

  it("on the phone, adds a line on Enter and hints at the Send button", () => {
    setEnterAddsLine(true);
    try {
      const h = handlers();
      const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
      const ta = el.querySelector<HTMLTextAreaElement>("textarea")!;
      expect(ta.placeholder).toContain("(tap Send to send");
      ta.value = "two";
      const ev = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
      ta.dispatchEvent(ev);
      expect(ev.defaultPrevented).toBe(false);
      expect(h.onSend).not.toHaveBeenCalled();
      el.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
      expect(h.onSend).toHaveBeenCalledWith("two");
    } finally {
      setEnterAddsLine(false);
    }
  });

  it("types a /command into the terminal instead of sending it as a reply, for agents that take them", () => {
    expect(isTerminalCommand("  /review")).toBe(true);
    expect(isTerminalCommand("review /x")).toBe(false);
    expect(isTerminalCommand("")).toBe(false);
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "", attachments: [{ name: "a.png", path: "/a.png" }] }, h);
    expect(el.querySelector<HTMLTextAreaElement>("textarea")!.placeholder).toContain("/command");
    const ta = el.querySelector<HTMLTextAreaElement>("textarea")!;
    ta.value = " /review the diff ";
    ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onCommand).toHaveBeenCalledWith("/review the diff");
    expect(h.onSend).not.toHaveBeenCalled();
    // Codex takes / commands too, but has no ! shell lines: one is just a reply there.
    const codex = renderModal({ card: { ...base, harness: "codex", hasInbox: false }, turns: [], status: null, draft: "" }, h);
    const ta2 = codex.querySelector<HTMLTextAreaElement>("textarea")!;
    ta2.value = "/status";
    codex.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
    expect(h.onCommand).toHaveBeenLastCalledWith("/status");
    ta2.value = "!ls";
    codex.querySelector<HTMLButtonElement>("button[data-action=send]")!.click();
    expect(h.onSend).toHaveBeenCalledWith("!ls");
    expect(h.onCommand).toHaveBeenCalledTimes(2);
  });

  it("types a !shell line into the terminal the same way", () => {
    expect(isTerminalCommand(" !ls")).toBe(true);
    expect(isTerminalCommand("ls !")).toBe(false);
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    expect(el.querySelector<HTMLTextAreaElement>("textarea")!.placeholder).toContain("!shell");
    const ta = el.querySelector<HTMLTextAreaElement>("textarea")!;
    ta.value = " ! git status ";
    ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onCommand).toHaveBeenCalledWith("! git status");
    expect(h.onSend).not.toHaveBeenCalled();
  });

  it("shows the awaiting banner with a terminal button, and a status line", () => {
    const h = handlers();
    const el = renderModal({ card: { ...base, state: "awaiting", awaiting: { kind: "permission", detail: "Bash: rm", questions: [] } }, turns: [], status: { ok: false, text: "boom" }, draft: "" }, h);
    expect(el.querySelector(".modal__banner")?.textContent).toContain("waiting for a decision");
    el.querySelector<HTMLButtonElement>(".modal__banner button")!.click();
    expect(h.onTerminal).toHaveBeenCalled();
    expect(el.querySelector(".modal__status")?.textContent).toBe("boom");
    expect(el.querySelector(".modal__status")?.className).toContain("modal__status--error");
  });

  it("keeps only its text and Open terminal in the banner while the menu asks", () => {
    const h = handlers();
    const q = renderModal({ card: asking, turns: [], status: null, draft: "", next: 0 }, h, 6000);
    const banner = q.querySelector(".modal__banner")!;
    expect(banner.textContent).toBe("This session is asking. Answer below or in its terminal.Open terminal");
    expect(banner.querySelector(".options, .menu")).toBeNull();
    expect([...banner.querySelectorAll("button")].map((b) => b.textContent)).toEqual(["Open terminal"]);
  });

  it("the menu is disabled inside the open delay", () => {
    const h = handlers();
    const early = renderModal({ card: asking, turns: [], status: null, draft: "", next: 0 }, h, 5500);
    expect(early.querySelector(".menu__rows")?.getAttribute("aria-disabled")).toBe("true");
    early.querySelector<HTMLElement>(".menu [data-row='0']")!.click();
    expect(h.onPick).not.toHaveBeenCalled();
    const q = renderModal({ card: asking, turns: [], status: null, draft: "", next: 0 }, h, 6000);
    expect(q.querySelector(".menu__rows")?.getAttribute("aria-disabled")).toBeNull();
    expect(q.querySelector(".menu .menu__desc")?.textContent).toBe("desc a");
    const row = q.querySelector<HTMLElement>(".menu [data-row='0']")!;
    row.click();
    expect(h.onPick).toHaveBeenCalledWith(0, { kind: "option", index: 0 }, row);
  });

  it("menu replaces the composer while asking", () => {
    const h = handlers();
    const q = renderModal({ card: asking, turns: [], status: null, draft: "", next: 0 }, h, 6000);
    expect(q.querySelector(".menu")).not.toBeNull();
    expect(q.querySelector(".modal__input")).toBeNull();
    expect(q.querySelector(".modal__composer")).toBeNull();
    // Once every question has an answer the composer is back until the card moves on.
    const answered = renderModal({ card: asking, turns: [], status: null, draft: "", next: 1 }, h, 6000);
    expect(answered.querySelector(".menu")).toBeNull();
    expect(answered.querySelector(".modal__input")).not.toBeNull();
  });

  it("hands the phone's menu no keyboard hints", () => {
    const h = handlers();
    expect(renderModal({ card: asking, turns: [], status: null, draft: "", next: 0 }, h, 6000).querySelector(".menu__hints")).not.toBeNull();
    setComposerOptions({ keyboardHints: false });
    expect(renderModal({ card: asking, turns: [], status: null, draft: "", next: 0 }, h, 6000).querySelector(".menu__hints")).toBeNull();
    setComposerOptions({ keyboardHints: true });
  });

  it("answers a multi-select question from the menu", () => {
    const multi = { ...asking, awaiting: { kind: "question" as const, detail: "Q?", questions: [{ question: "Q?", header: "H", multiSelect: true, options: [{ label: "A", description: "" }, { label: "B", description: "" }] }] } };
    const h = handlers();
    const el = renderModal({ card: multi, turns: [], status: null, draft: "", next: 0 }, h, 6000);
    expect(el.querySelector(".modal__banner")?.textContent).toContain("Answer below");
    el.querySelector<HTMLElement>(".menu [data-row='1']")!.click();
    const send = el.querySelector<HTMLButtonElement>(".menu button[data-action=options]")!;
    send.click();
    expect(h.onPick).toHaveBeenCalledWith(0, { kind: "options", indexes: [1] }, send);
  });

  it("Stop shows only when canStop, as an icon in its slot beside the box", () => {
    const h = handlers();
    const working = { ...base, state: "working" as const, stateSince: 5000 };
    const el = renderModal({ card: working, turns: [], status: null, draft: "" }, h, 6000);
    const stop = el.querySelector<HTMLButtonElement>(".modal__composer .modal__side .modal__stop-slot button[data-action=stop]")!;
    expect(stop.textContent!.trim()).toBe("");
    expect(stop.querySelector("svg.icon-stop")).not.toBeNull();
    expect(stop.getAttribute("aria-label")).toBe("Stop");
    expect(stop.disabled).toBe(false);
    stop.click();
    expect(h.onStop).toHaveBeenCalledWith(stop);
    expect(renderModal({ card: working, turns: [], status: null, draft: "" }, h, 5500).querySelector<HTMLButtonElement>("button[data-action=stop]")!.disabled).toBe(true);
    expect(renderModal({ card: base, turns: [], status: null, draft: "" }, h, 6000).querySelector("button[data-action=stop]")).toBeNull();
    expect(renderModal({ card: { ...working, shell: true }, turns: [], status: null, draft: "" }, h, 6000).querySelector("button[data-action=stop]")).toBeNull();
    expect(renderModal({ card: { ...working, harness: "kiro" }, turns: [], status: null, draft: "" }, h, 6000).querySelector("button[data-action=stop]")).toBeNull();
    // While asking, Stop sits in the menu's foot.
    const q = renderModal({ card: asking, turns: [], status: null, draft: "", next: 0 }, h, 6000);
    expect(q.querySelector(".menu__foot button[data-action=stop]")).not.toBeNull();
  });

  it("keeps Stop's slot with nothing to stop, between the box and Send", () => {
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, handlers(), 6000);
    const side = el.querySelector(".modal__composer .modal__side")!;
    expect(side.previousElementSibling?.tagName).toBe("TEXTAREA");
    expect(side.nextElementSibling?.getAttribute("data-action")).toBe("send");
    const slot = side.querySelector(".modal__stop-slot")!;
    expect(slot.childElementCount).toBe(0);
  });

  it("puts Stop into its slot on a repaint, keeping the box and its draft", () => {
    const h = handlers();
    const root = renderModal({ card: base, turns: [], status: null, draft: "" }, h, 6000);
    const ta = root.querySelector<HTMLTextAreaElement>("textarea")!;
    ta.value = "half typed";
    const working = { ...base, state: "working" as const, stateSince: 5000 };
    patchModal(root, renderModal({ card: working, turns: [], status: null, draft: "" }, h, 6000));
    expect(root.querySelector(".modal__stop-slot button[data-action=stop]")).not.toBeNull();
    expect(root.querySelectorAll(".modal__stop-slot")).toHaveLength(1);
    expect(root.querySelector("textarea")).toBe(ta);
    expect(ta.value).toBe("half typed");
    patchModal(root, renderModal({ card: base, turns: [], status: null, draft: "" }, h, 6000));
    expect(root.querySelector(".modal__stop-slot")!.childElementCount).toBe(0);
  });

  it("shows the machine in the header and drops the terminal button from the awaiting banner for a remote card", () => {
    const h = handlers();
    const remote = { ...base, machine: "laptop", state: "awaiting" as const, awaiting: { kind: "permission" as const, detail: "Bash: rm", questions: [] } };
    const el = renderModal({ card: remote, turns: [], status: null, draft: "" }, h);
    expect(el.querySelector(".card__remote")?.getAttribute("title")).toBe("Runs on laptop");
    expect(el.querySelector(".modal__banner button")).toBeNull();
    const local = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    expect(local.querySelector(".card__remote")).toBeNull();
  });

  it("names the machine's address in the header glyph's tooltip, once", () => {
    const h = handlers();
    const plain = renderModal({ card: { ...base, machine: "Gnowee", machineAddress: "192.168.55.70" }, turns: [], status: null, draft: "" }, h);
    expect(plain.querySelector(".card__remote")?.getAttribute("title")).toBe("Runs on Gnowee, 192.168.55.70");
    const twin = renderModal({ card: { ...base, machine: "Gnowee (192.168.55.70)", machineAddress: "192.168.55.70" }, turns: [], status: null, draft: "" }, h);
    expect(twin.querySelector(".card__remote")?.getAttribute("title")).toBe("Runs on Gnowee (192.168.55.70)");
    const win = renderModal({ card: { ...base, machine: "Gnowee", machineAddress: "192.168.55.70", machinePlatform: "windows" }, turns: [], status: null, draft: "" }, h);
    expect(win.querySelector(".card__remote")?.getAttribute("title")).toBe("Runs on Gnowee (Windows), 192.168.55.70");
  });

  it("names the tmux session in the header glyph's tooltip", () => {
    const h = handlers();
    const el = renderModal(
      { card: { ...base, machine: "laptop", machineAddress: "10.0.0.9", machinePlatform: "macos", terminal: "maya-1a2b3c4d" }, turns: [], status: null, draft: "" },
      h,
    );
    expect(el.querySelector(".card__remote")?.getAttribute("title")).toBe("Runs on laptop (macOS), 10.0.0.9; attach: tmux attach -t maya-1a2b3c4d");
  });

  it("never suggests the terminal in the awaiting banner for a remote card, naming the machine instead", () => {
    const h = handlers();
    const permission = renderModal(
      { card: { ...base, machine: "laptop", state: "awaiting" as const, awaiting: { kind: "permission" as const, detail: "Bash: rm", questions: [] } }, turns: [], status: null, draft: "" },
      h,
    );
    expect(permission.querySelector(".modal__banner")?.textContent).not.toContain("terminal");
    expect(permission.querySelector(".modal__banner")?.textContent).toContain("waiting for a decision on laptop");

    const prose = renderModal(
      {
        card: { ...base, machine: "laptop", state: "awaiting" as const, awaiting: { kind: "text" as const, detail: "Create it as drafted?", questions: [] } },
        turns: [],
        status: null,
        draft: "",
      },
      h,
    );
    expect(prose.querySelector(".modal__banner")?.textContent).not.toContain("terminal");
    expect(prose.querySelector(".modal__banner")?.textContent).toContain("Reply below.");

    const question = renderModal({ card: { ...asking, machine: "laptop" }, turns: [], status: null, draft: "", next: 0 }, h, 6000);
    expect(question.querySelector(".modal__banner")?.textContent).not.toContain("terminal");
    expect(question.querySelector(".modal__banner")?.textContent).toBe("This session is asking. Answer below.");
  });

  it("closes on backdrop click and on the close button", () => {
    const h = handlers();
    const el = renderModal({ card: base, turns: [], status: null, draft: "" }, h);
    el.querySelector<HTMLElement>(".modal__backdrop")!.click();
    el.querySelector<HTMLButtonElement>("button[data-action=close]")!.click();
    expect(h.onClose).toHaveBeenCalledTimes(2);
  });
});

describe("an attachment's size", () => {
  it("is refused over the backend's 20 MB cap before the file is read, with the backend's own words", () => {
    expect(attachmentTooLarge(0)).toBeNull();
    expect(attachmentTooLarge(MAX_ATTACHMENT_BYTES)).toBeNull();
    expect(attachmentTooLarge(MAX_ATTACHMENT_BYTES + 1)).toBe("The file is too large (over 20 MB).");
  });
});

describe("the Attach button", () => {
  it("is absent by default and, when on, hands picked files to onPasteFiles", () => {
    const h = handlers();
    const model = { card: base, turns: [], status: null, draft: "" };
    expect(renderModal(model, h).querySelector("button[data-action=attach]")).toBeNull();
    setComposerOptions({ attachButton: true });
    try {
      const el = renderModal(model, h);
      const attach = el.querySelector<HTMLButtonElement>("button[data-action=attach]")!;
      const pick = el.querySelector<HTMLInputElement>("input[type=file]")!;
      expect(pick.multiple).toBe(true);
      expect(pick.hidden).toBe(true);
      const file = new File(["hi"], "note.txt", { type: "text/plain" });
      Object.defineProperty(pick, "files", { value: [file] });
      pick.dispatchEvent(new Event("change"));
      expect(h.onPasteFiles).toHaveBeenCalledWith([{ name: "note.txt", file }]);
      expect(attach.textContent!.trim()).toBe("");
      expect(attach.querySelector("svg.icon-attach")).not.toBeNull();
      expect(attach.getAttribute("aria-label")).toBe("Attach files");
      expect(attach.nextElementSibling?.classList.contains("modal__stop-slot")).toBe(true);
    } finally {
      setComposerOptions({ attachButton: false });
    }
  });
});

describe("replyStatus", () => {
  it("says whether a reply went in as the user or as another session", () => {
    expect(replyStatus("typed")).toEqual({ ok: true, text: "Sent as you" });
    expect(replyStatus("inbox")).toEqual({ ok: true, warn: true, text: "Sent as a message from another session: it can't approve anything" });
    expect(replyStatus(null)).toEqual({ ok: true, text: "Delivered" });
  });
});

describe("renderModal notices and statuses", () => {
  it("shows a notice as a line with no speaker", () => {
    const el = renderModal({ card: base, turns: [{ kind: "tool", text: "Interrupted", notice: true }], status: null, draft: "" }, handlers());
    const t = el.querySelector(".turn--notice")!;
    expect(t.querySelector(".turn__who")).toBeNull();
    expect(t.textContent).toBe("Interrupted");
  });

  it("colours an inbox fallback as a warning", () => {
    const el = renderModal({ card: base, turns: [], status: replyStatus("inbox"), draft: "" }, handlers());
    expect(el.querySelector(".modal__status")?.className).toBe("modal__status modal__status--warn");
  });

  it("tells the user to answer a pending decision before replying", () => {
    const awaiting = { ...base, state: "awaiting" as const, awaiting: { kind: "permission" as const, detail: "Bash: git push", questions: [] } };
    const el = renderModal({ card: awaiting, turns: [], status: null, draft: "" }, handlers());
    expect(el.querySelector(".modal__banner")?.textContent).toContain("Answer it there before replying.");
  });
});

describe("viewer theme", () => {
  it("draws the terminal look's markers and prompt, the chat look without the class", () => {
    const term = renderModal({ card: base, turns, status: null, draft: "", theme: "terminal" }, handlers());
    expect(term.classList.contains("modal--terminal")).toBe(true);
    expect([...term.querySelectorAll(".turn")].map((t) => t.querySelector(".turn__mark")?.textContent ?? "")).toEqual([">", "⏺", "⏺", ""]);
    expect(term.querySelector(".modal__prompt")?.textContent).toBe(">");
    const chat = renderModal({ card: base, turns, status: null, draft: "" }, handlers());
    expect(chat.classList.contains("modal--terminal")).toBe(false);
  });

  it("hides the markers in the chat look and draws the terminal look's colours and font", () => {
    expect(css(".turn__mark").display).toBe("none");
    expect(css(".modal__prompt").display).toBe("none");
    expect(css(".modal--terminal .turn__mark").display).toBe("inline");
    expect(css(".modal--terminal .modal__panel")).toMatchObject({ background: "#0a0a0a", color: "#e8e2d4" });
    expect(css(".modal--terminal .turn")["font-family"]).toBe("ui-monospace, SFMono-Regular, Menlo, monospace");
  });

  it("gives the terminal look's user lines a lighter row, as the CLI does, in both themes", () => {
    expect(css(".modal--terminal .turn--user")).toMatchObject({ background: "#1a1915", padding: "4px 6px", margin: "0 -6px" });
    expect(css(':root[data-theme="light"] .modal--terminal .turn--user').background).toBe("color-mix(in srgb, var(--bg) 70%, transparent)");
  });

  it("keeps a multi-line tool call whole in one .turn__text, in both looks", () => {
    const text = "Bash(cat <<EOF\nline two\nEOF)";
    for (const theme of ["terminal", undefined] as const) {
      const el = renderModal({ card: base, turns: [{ kind: "tool", text }], status: null, draft: "", theme }, handlers());
      expect(el.querySelectorAll(".turn--tool .turn__text").length).toBe(1);
      expect(el.querySelector(".turn--tool .turn__text")?.textContent).toBe(text);
      expect(el.querySelector(".turn__result")).toBeNull();
    }
  });

  it("the header toggle asks for the other look, titled for what it switches to", () => {
    const h = { ...handlers(), onToggleTheme: vi.fn() };
    const chat = renderModal({ card: base, turns, status: null, draft: "" }, h);
    const toggle = chat.querySelector<HTMLButtonElement>("button[data-action=theme]")!;
    expect(toggle.title).toBe("Terminal look");
    toggle.click();
    expect(h.onToggleTheme).toHaveBeenCalled();
    expect(renderModal({ card: base, turns, status: null, draft: "", theme: "terminal" }, h).querySelector<HTMLButtonElement>("button[data-action=theme]")!.title).toBe("Chat look");
  });

  it("setViewerTheme redraws an open panel at once", () => {
    const host = document.createElement("div");
    host.id = "modal-host";
    document.body.append(host);
    host.append(renderModal({ card: base, turns, status: null, draft: "" }, handlers()));
    setViewerTheme("terminal");
    expect(host.querySelector(".modal")!.classList.contains("modal--terminal")).toBe(true);
    expect(host.querySelector<HTMLButtonElement>(".modal__theme")!.title).toBe("Chat look");
    setViewerTheme("chat");
    expect(host.querySelector(".modal")!.classList.contains("modal--terminal")).toBe(false);
    host.remove();
  });
});

describe("tool output in the viewer", () => {
  it("draws a tool call with its result in both looks, through the one renderer", () => {
    const t: Turn = { kind: "tool", text: "Bash(ls)", output: "a.rs\nb.rs", outputLines: 2 };
    for (const theme of ["terminal", undefined] as const) {
      const el = renderModal({ card: base, turns: [t], status: null, draft: "", theme }, handlers());
      expect(el.querySelector(".turn--tool .turn__row")?.textContent).toBe("▸ Bash · ls");
      expect(el.querySelector(".turn--tool .turn__text")?.textContent).toBe("Bash(ls)");
      expect(el.querySelector(".turn--tool .turn__out")?.textContent).toBe("a.rs\nb.rs");
    }
  });
});

describe("working and status lines", () => {
  const busy: Card = { ...base, state: "working", stateSince: 1_000, model: "claude-opus-5", branch: "feat/x", pr: { number: 12, url: "u", state: "open" }, context: { used: 84_000, window: 200_000, percent: 42 } };

  it("says how long the session has worked", () => {
    expect(workingFor(4_000)).toBe("4s");
    expect(workingFor(724_000)).toBe("12m 4s");
    expect(workingFor(3_725_000)).toBe("1h 2m");
    expect(workingFor(-5_000)).toBe("0s");
  });

  it("shows ✻ Working… while the session works, in both looks", () => {
    for (const theme of ["terminal", "chat"] as const) {
      const el = renderModal({ card: busy, turns, status: null, draft: "", theme }, handlers(), 1_000 + 724_000);
      expect(el.querySelector(".modal__history .modal__working")?.textContent).toBe("✻ Working… (12m 4s)");
    }
    expect(renderModal({ card: base, turns, status: null, draft: "" }, handlers()).querySelector(".modal__working")).toBeNull();
  });

  it("the_terminal_foot_shows_the_recorded_line_when_there_is_one", () => {
    const card: Card = { ...busy, statusLine: "\u001b[1mOpus\u001b[0m │ 62%" };
    expect(statusLine(card)).toBe(card.statusLine);
    const el = renderModal({ card, turns, status: null, draft: "", theme: "terminal" }, handlers(), 2_000);
    const foot = el.querySelector(".modal__composer + .modal__statusline--foot")!;
    expect(foot.textContent).toBe("Opus │ 62%");
    expect(foot.querySelector(".ansi-b")).not.toBeNull();
    expect(foot.classList.contains("modal__statusline--recorded")).toBe(true);
  });

  it("mayas_own_line_appends_limits_and_cost_without_a_recording", () => {
    expect(statusLine(busy)).toBe("claude-opus-5 · eye · feat/x · PR #12 · ctx 42%");
    expect(statusLine({ ...busy, pr: { number: 3, url: "u", state: "open", forge: "gitlab" } })).toBe("claude-opus-5 · eye · feat/x · MR !3 · ctx 42%");
    expect(statusLine(base)).toBe("eye");
    const card: Card = {
      ...busy,
      limits: { account: null, readAt: 1, windows: [{ label: "5h", percent: 78, resetsAt: null }, { label: "7d", percent: 41, resetsAt: null }] },
      usage: { input: 0, cachedInput: 0, cacheWrite: 0, output: 0, cost: { micros: 4_120_000, unit: "usd", estimated: true, models: [] } },
    };
    const line = "claude-opus-5 · eye · feat/x · PR #12 · ctx 42% · 5h 78% · 7d 41% · $4.12 est.";
    expect(statusLine(card)).toBe(line);
    const passed: Card = { ...card, limits: { ...card.limits!, windows: [{ label: "5h", percent: 78, resetsAt: 1 }, { label: "7d", percent: 41, resetsAt: null }] } };
    expect(statusLine(passed, 2_000), "a window whose reset passed").toBe("claude-opus-5 · eye · feat/x · PR #12 · ctx 42% · 5h reset · 7d 41% · $4.12 est.");
    const el = renderModal({ card, turns, status: null, draft: "", theme: "terminal" }, handlers(), 2_000);
    const foot = el.querySelector(".modal__composer + .modal__statusline--foot")!;
    expect(foot.textContent).toBe(line);
    expect(foot.classList.contains("modal__statusline--recorded")).toBe(false);
    expect(el.querySelector(".modal__titles .modal__statusline--head")?.textContent).toBe("claude-opus-5 · feat/x");
  });

  it("shows the foot in the terminal look and the header part in the chat look", () => {
    expect(css(".modal__statusline--foot").display).toBe("none");
    expect(css(".modal--terminal .modal__statusline--foot").display).toBe("block");
    expect(css(".modal--terminal .modal__statusline--head").display).toBe("none");
  });

  it("scrolls a recorded line wider than the panel inside the foot instead of overflowing it", () => {
    expect(css(".modal__statusline--recorded")).toMatchObject({ "white-space": "pre", "overflow-x": "auto", "overflow-y": "hidden" });
    // No look sets the foot's overflow back.
    const foot = RULES.filter((r) => r.selectors.some((sel) => /modal__statusline--(foot|recorded)/.test(sel)));
    expect(foot.length).toBeGreaterThan(0);
    for (const r of foot) for (const prop of ["overflow", "overflow-x"]) expect(r.decls[prop], `${r.selectors.join(", ")} ${prop}`).not.toBe("visible");
  });

  it("a repaint carries the status lines and the working line along", () => {
    const root = renderModal({ card: base, turns, status: null, draft: "" }, handlers());
    patchModal(root, renderModal({ card: busy, turns, status: null, draft: "" }, handlers(), 2_000));
    expect(root.querySelector(".modal__statusline--head")?.textContent).toBe("claude-opus-5 · feat/x");
    expect(root.querySelector(".modal__statusline--foot")?.textContent).toBe("claude-opus-5 · eye · feat/x · PR #12 · ctx 42%");
    expect(root.querySelector(".modal__working")?.textContent).toBe("✻ Working… (1s)");
  });
});

describe("the open session view while a session asks", () => {
  const flush = () => new Promise((r) => setTimeout(r, 0));
  const host = () => document.getElementById("modal-host")!;
  const key = (target: EventTarget, k: string) => target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
  const calls = (cmd: string) => invoke.mock.calls.filter(([c]) => c === cmd);

  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div>';
    invoke.mockReset();
    invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "session_history" ? [] : null));
  });

  it("opening a window nudges its agent's account limits, and a failed nudge is ignored", async () => {
    invoke.mockImplementation((cmd: string) => (cmd === "nudge_limits" ? Promise.reject(new Error("gone")) : Promise.resolve(cmd === "session_history" ? [] : null)));
    await openModal({ ...base, sessionId: "m0", harness: "antigravity" });
    expect(calls("nudge_limits")).toEqual([["nudge_limits", { sessionId: "m0" }]]);
    expect(host().querySelector(".modal__status")?.textContent ?? "").toBe("");
    closeModal();
  });

  it("menu replaces the composer while asking and the composer returns after, with the draft", async () => {
    const working = { ...base, sessionId: "m1", state: "working" as const, stateSince: Date.now() - 5000 };
    await openModal(working);
    host().querySelector<HTMLTextAreaElement>(".modal__input")!.value = "half a thought";
    refreshModal([{ ...asking, sessionId: "m1", stateSince: Date.now() - 5000 }]);
    await flush();
    expect(host().querySelector(".menu")).not.toBeNull();
    expect(host().querySelector(".modal__input")).toBeNull();
    refreshModal([{ ...working, stateSince: Date.now() - 2000 }]);
    await flush();
    expect(host().querySelector(".menu")).toBeNull();
    expect(host().querySelector<HTMLTextAreaElement>(".modal__input")?.value).toBe("half a thought");
    closeModal();
  });

  it("keeps each session's unsent message when its window closes, and gives it back when it opens again", async () => {
    const one = { ...base, sessionId: "d1" };
    await openModal(one);
    host().querySelector<HTMLTextAreaElement>(".modal__input")!.value = "half a thought";
    closeModal();
    await openModal({ ...base, sessionId: "d2" });
    expect(host().querySelector<HTMLTextAreaElement>(".modal__input")!.value).toBe("");
    closeModal();
    await openModal(one);
    expect(host().querySelector<HTMLTextAreaElement>(".modal__input")!.value).toBe("half a thought");
    closeModal();
  });

  it("keeps the unsent message when the window closes while the session asks", async () => {
    const working = { ...base, sessionId: "d3", state: "working" as const, stateSince: Date.now() - 5000 };
    await openModal(working);
    host().querySelector<HTMLTextAreaElement>(".modal__input")!.value = "for later";
    refreshModal([{ ...asking, sessionId: "d3", stateSince: Date.now() - 5000 }]);
    await flush();
    closeModal();
    await openModal(working);
    expect(host().querySelector<HTMLTextAreaElement>(".modal__input")!.value).toBe("for later");
    closeModal();
  });

  it("forgets the message once it is sent", async () => {
    const card = { ...base, sessionId: "d4" };
    await openModal(card);
    host().querySelector<HTMLTextAreaElement>(".modal__input")!.value = "ship it";
    host().querySelector<HTMLButtonElement>(".modal__composer button[data-action=send]")!.click();
    await flush();
    await flush();
    expect(calls("send_reply")).toHaveLength(1);
    closeModal();
    await openModal(card);
    expect(host().querySelector<HTMLTextAreaElement>(".modal__input")!.value).toBe("");
    closeModal();
  });

  it("keeps the menu, its focus and its own box through a repaint of the same question", async () => {
    const card = { ...asking, sessionId: "m2", stateSince: Date.now() - 5000 };
    await openModal(card);
    const box = host().querySelector<HTMLTextAreaElement>(".menu textarea")!;
    box.value = "Redis";
    box.focus();
    refreshModal([{ ...card, hasInbox: false }]);
    await flush();
    expect(host().querySelector(".menu textarea")).toBe(box);
    expect(document.activeElement).toBe(box);
    closeModal();
  });

  it("moves the usage strip on a board refresh that repaints nothing else, and leaves an unchanged one be", async () => {
    const card: Card = { ...base, sessionId: "u1", machine: "laptop" };
    await openModal(card);
    expect(host().querySelector(".usage__note")?.textContent).toBe("limits not read yet");
    const limits = { account: null, windows: [{ label: "5h", percent: 33, resetsAt: null }], readAt: Date.now() };
    refreshModal([{ ...card, limits }]);
    const strip = host().querySelector(".usage");
    expect(strip?.querySelector(".usage__meter[data-kind=limit] .usage__pct")?.textContent).toBe("33%");
    refreshModal([{ ...card, limits }]);
    expect(host().querySelector(".usage"), "the same strip, so a tooltip being read stays").toBe(strip);
    closeModal();
  });

  it("moves the recorded status line on a board refresh that repaints nothing else, and leaves an unchanged one be", async () => {
    const card: Card = { ...base, sessionId: "u2", machine: "laptop", statusLine: "Opus · 10%" };
    await openModal(card);
    const foot = () => host().querySelector(".modal__statusline--foot");
    expect(foot()?.textContent).toBe("Opus · 10%");
    refreshModal([{ ...card, statusLine: "\u001b[1mOpus\u001b[0m · 12%" }]);
    const moved = foot();
    expect(moved?.textContent).toBe("Opus · 12%");
    expect(moved?.querySelector(".ansi-b")?.textContent).toBe("Opus");
    refreshModal([{ ...card, statusLine: "\u001b[1mOpus\u001b[0m · 12%" }]);
    expect(foot(), "the same foot when it reads the same").toBe(moved);
    // Without a recording, Maya's own line follows the card's limits.
    const limits = { account: null, windows: [{ label: "5h", percent: 33, resetsAt: null }], readAt: Date.now() };
    refreshModal([{ ...card, statusLine: null, limits }]);
    expect(foot()?.textContent).toBe("eye · 5h 33%");
    expect(foot()?.classList.contains("modal__statusline--recorded")).toBe(false);
    closeModal();
  });

  it("Escape still closes the view while the menu is shown", async () => {
    await openModal({ ...asking, sessionId: "m3", stateSince: Date.now() - 5000 });
    const menu = host().querySelector<HTMLElement>(".menu")!;
    menu.focus();
    key(menu, "Escape");
    expect(host().childElementCount).toBe(0);
    await openModal({ ...asking, sessionId: "m3", stateSince: Date.now() - 5000 });
    key(host().querySelector(".menu textarea")!, "Escape");
    expect(host().childElementCount).toBe(0);
  });

  it("number keys act on the menu only once it has focus, and send the pick", async () => {
    const card = { ...asking, sessionId: "m4", stateSince: Date.now() - 5000 };
    await openModal(card);
    key(document, "1");
    expect(calls("answer_question")).toHaveLength(0);
    const menu = host().querySelector<HTMLElement>(".menu")!;
    menu.focus();
    key(menu, "1");
    expect(calls("answer_question")).toEqual([["answer_question", { sessionId: "m4", askId: card.stateSince, questionIndex: 0, optionIndex: 0 }]]);
    await flush();
    expect(host().querySelector(".modal__status")?.textContent).toBe("Answer sent to the terminal");
    closeModal();
  });

  it("Enter in the own box sends the words as the answer", async () => {
    const card = { ...asking, sessionId: "m5", stateSince: Date.now() - 5000 };
    await openModal(card);
    const box = host().querySelector<HTMLTextAreaElement>(".menu textarea")!;
    box.value = "Use Redis";
    key(box, "Enter");
    expect(calls("answer_pick")).toEqual([["answer_pick", { sessionId: "m5", askId: card.stateSince, questionIndex: 0, pick: { kind: "own", text: "Use Redis" } }]]);
    closeModal();
  });

  it("a second Stop is ignored until the card changes", async () => {
    const working = { ...base, sessionId: "m6", state: "working" as const, stateSince: Date.now() - 5000 };
    await openModal(working);
    host().querySelector<HTMLButtonElement>("button[data-action=stop]")!.click();
    expect(calls("stop_session")).toEqual([["stop_session", { sessionId: "m6" }]]);
    await flush();
    refreshModal([{ ...working }]);
    await flush();
    const again = host().querySelector<HTMLButtonElement>("button[data-action=stop]")!;
    expect(again.disabled).toBe(true);
    again.click();
    expect(calls("stop_session")).toHaveLength(1);
    refreshModal([{ ...working, stateSince: Date.now() - 2000 }]);
    await flush();
    expect(host().querySelector<HTMLButtonElement>("button[data-action=stop]")!.disabled).toBe(false);
    closeModal();
  });

  it("shows the backend's error in the status line when a stop or a pick fails", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "session_history") return Promise.resolve([]);
      return Promise.reject(cmd === "stop_session" ? "Maya needs Accessibility permission to press Esc in Terminal." : "The question has changed; pick again.");
    });
    const card = { ...asking, sessionId: "m7", stateSince: Date.now() - 5000 };
    await openModal(card);
    host().querySelector<HTMLButtonElement>("button[data-action=stop]")!.click();
    await flush();
    expect(host().querySelector(".modal__status")?.textContent).toBe("Maya needs Accessibility permission to press Esc in Terminal.");
    expect(host().querySelector<HTMLButtonElement>("button[data-action=stop]")!.disabled).toBe(false);
    host().querySelector<HTMLElement>(".menu [data-row='0']")!.click();
    await flush();
    expect(host().querySelector(".modal__status")?.textContent).toBe("The question has changed; pick again.");
    closeModal();
  });
});

describe("a Native session's live terminal", () => {
  const flush = () => new Promise((r) => setTimeout(r, 0));
  const host = () => document.getElementById("modal-host")!;
  const native: Card = { ...base, sessionId: "n1", pid: 42, native: true };
  const key = (target: EventTarget, k: string) => target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));

  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div>';
    invoke.mockReset();
    invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "session_history" ? turns : null));
    live.mounts.length = 0;
  });

  it("is live only for a local Native card in the terminal look", () => {
    expect(isLive(native, "terminal")).toBe(true);
    expect(isLive(native, "chat")).toBe(false);
    expect(isLive(native, undefined)).toBe(false);
    expect(isLive({ ...native, machine: "laptop" }, "terminal")).toBe(false);
    expect(isLive(base, "terminal")).toBe(false);
  });

  it("a local Native card in the terminal look is its latest reply over a live terminal, and nothing else", () => {
    for (const card of [native, { ...asking, native: true, stateSince: 0 }]) {
      const el = renderModal({ card, turns, status: null, draft: "", theme: "terminal" }, handlers(), 10_000);
      expect(el.querySelector(".modal__head")).not.toBeNull();
      expect(el.querySelector(".modal__live")).not.toBeNull();
      expect(el.querySelector(".modal__statusline--foot")).not.toBeNull();
      for (const gone of [".modal__composer", ".modal__banner", ".modal__history", ".menu", ".modal__tweaks", ".modal__chips"]) expect(el.querySelector(gone), gone).toBeNull();
      const panel = el.querySelector(".modal__panel")!;
      expect([...panel.children].map((c) => c.className)).toEqual(["modal__head", "modal__reply", "modal__live", "modal__statusline modal__statusline--foot"]);
    }
  });

  it("the live terminal fills the panel between the head and the status line, in the look's colours", () => {
    expect(css(".modal__live")).toMatchObject({ flex: "1", "min-height": "0", background: "var(--term-bg)", overflow: "hidden" });
    // Padded inside the terminal, which the fit add-on takes off, never on the parent it measures.
    expect(css(".modal__live .xterm")).toMatchObject({ height: "100%", padding: "8px 16px 4px" });
    expect(css(".modal__live").padding).toBeUndefined();
    expect(css(".modal--terminal .modal__live")).toMatchObject({ "--term-bg": "#0a0a0a", "--term-fg": "#e8e2d4" });
    expect(css(':root[data-theme="light"] .modal--terminal .modal__live')).toMatchObject({ "--term-bg": "#fffdf8", "--term-fg": "#231f14" });
  });

  it("a local Native card in the chat look keeps its reply box", () => {
    const el = renderModal({ card: native, turns, status: null, draft: "", theme: "chat" }, handlers());
    expect(el.querySelector(".modal__live")).toBeNull();
    expect(el.querySelector(".modal__composer")).not.toBeNull();
    expect(el.querySelector(".modal__history")).not.toBeNull();
  });

  it("a local Native card in the chat look is answered below, with no Open terminal button", () => {
    const ask = { ...asking, native: true, stateSince: 0 };
    const el = renderModal({ card: ask, turns, status: null, draft: "", theme: "chat" }, handlers(), 10_000);
    expect(el.querySelector(".modal__banner")?.textContent).toBe("This session is asking. Answer below.");
    expect(el.querySelector(".modal__banner button")).toBeNull();
    const prose = { ...base, native: true, state: "awaiting" as const, awaiting: { kind: "text" as const, detail: "Ship it?", questions: [] } };
    expect(renderModal({ card: prose, turns, status: null, draft: "" }, handlers()).querySelector(".modal__banner")?.textContent).toBe('This session asked you something. Reply below. "Ship it?"');
  });

  it("a remote Native card in the terminal look shows the transcript", () => {
    const el = renderModal({ card: { ...native, machine: "laptop" }, turns, status: null, draft: "", theme: "terminal" }, handlers());
    expect(el.querySelector(".modal__live")).toBeNull();
    expect(el.querySelector(".modal__history")).not.toBeNull();
  });

  it("a repaint keeps the live terminal's element", () => {
    const root = renderModal({ card: native, turns, status: null, draft: "", theme: "terminal" }, handlers());
    const node = root.querySelector(".modal__live");
    expect(node).not.toBeNull();
    patchModal(root, renderModal({ card: { ...native, state: "working" }, turns, status: null, draft: "", theme: "terminal" }, handlers()));
    expect(root.querySelector(".modal__live")).toBe(node);
    expect(root.querySelector(".modal__state")?.textContent).toBe("Working");
  });

  it("opening mounts the terminal once for the card's pid and focuses it; board refreshes keep it", async () => {
    setViewerTheme("terminal");
    await openModal(native);
    await flush();
    expect(live.mounts).toHaveLength(1);
    const [m] = live.mounts;
    expect(m.pid).toBe(42);
    expect(m.host).toBe(host().querySelector(".modal__live"));
    expect(m.focus).toHaveBeenCalled();
    refreshModal([{ ...native, state: "working", stateSince: 5 }]);
    await flush();
    refreshModal([{ ...native, state: "idle", stateSince: 9 }]);
    await flush();
    expect(live.mounts).toHaveLength(1);
    expect(host().querySelector(".modal__live")).toBe(m.host);
    expect(m.dispose).not.toHaveBeenCalled();
    closeModal();
    expect(m.dispose).toHaveBeenCalledTimes(1);
    setViewerTheme("chat");
  });

  it("closes the window, as its × does, when the session in its terminal ends", async () => {
    setViewerTheme("terminal");
    const dismissed = vi.fn();
    setOnDismiss(dismissed);
    await openModal(native);
    await flush();
    const [m] = live.mounts;
    m.opts.onEnd!();
    expect(sessionWindowOpen()).toBe(false);
    expect(m.dispose).toHaveBeenCalledTimes(1);
    expect(dismissed).toHaveBeenCalledTimes(1);
    setOnDismiss(null);
    setViewerTheme("chat");
  });

  it("an end from a terminal no longer shown leaves the open window be", async () => {
    setViewerTheme("terminal");
    await openModal(native);
    await flush();
    const [first] = live.mounts;
    closeModal();
    await openModal(native);
    await flush();
    first.opts.onEnd!();
    expect(sessionWindowOpen()).toBe(true);
    expect(live.mounts[1].dispose).not.toHaveBeenCalled();
    closeModal();
    setViewerTheme("chat");
  });

  it("switching to the chat look disposes the terminal, and back mounts a new one", async () => {
    setViewerTheme("terminal");
    await openModal(native);
    await flush();
    const [first] = live.mounts;
    setViewerTheme("chat");
    expect(first.dispose).toHaveBeenCalledTimes(1);
    expect(host().querySelector(".modal__live")).toBeNull();
    expect(host().querySelector(".modal__composer")).not.toBeNull();
    setViewerTheme("terminal");
    await flush();
    expect(live.mounts).toHaveLength(2);
    expect(host().querySelector(".modal__live")).toBe(live.mounts[1].host);
    closeModal();
    setViewerTheme("chat");
  });

  it("switching to the chat look before the terminal's code has loaded mounts nothing", async () => {
    setViewerTheme("terminal");
    const opening = openModal(native);
    setViewerTheme("chat");
    await opening;
    await flush();
    expect(live.mounts).toHaveLength(0);
    closeModal();
  });

  it("turns still load while live", async () => {
    const history = () => invoke.mock.calls.filter((c) => c[0] === "session_history").length;
    setViewerTheme("terminal");
    await openModal(native);
    expect(history()).toBe(1);
    refreshModal([{ ...native, state: "working", stateSince: 5 }]);
    await flush();
    expect(history()).toBe(2);
    expect(host().querySelector(".modal__state")?.textContent).toBe("Working");
    expect(host().querySelector(".modal__reply .md")?.textContent?.trim()).toBe("hello");
    setViewerTheme("chat");
    await flush();
    expect(host().querySelectorAll(".modal__history .turn")).toHaveLength(turns.length);
    closeModal();
  });

  it("the live look shows the latest reply above the terminal", () => {
    const said: Turn[] = [{ kind: "assistant", text: "first" }, { kind: "user", text: "x" }, { kind: "assistant", text: "**second**" }];
    const el = renderModal({ card: native, turns: said, status: null, draft: "", theme: "terminal" }, handlers());
    const panel = el.querySelector(".modal__panel")!;
    const names = [...panel.children].map((c) => c.className);
    expect(names.indexOf("modal__reply")).toBeGreaterThan(-1);
    expect(names.indexOf("modal__reply")).toBe(names.indexOf("modal__live") - 1);
    expect(el.querySelector(".modal__reply-title")?.textContent).toBe("Latest reply");
    expect(el.querySelector(".modal__reply strong")?.textContent).toBe("second");
    expect(el.querySelector(".modal__reply")?.textContent).not.toContain("first");
    // A notice is no reply.
    expect(lastReply([...said, { kind: "assistant", text: "Compacted", notice: true }, { kind: "tool", text: "Bash: ls" }])).toBe(said[2]);
    expect(lastReply([{ kind: "user", text: "x" }])).toBeUndefined();
  });

  it("no reply yet", () => {
    const el = renderModal({ card: native, turns: [{ kind: "user", text: "x" }, { kind: "tool", text: "Bash: ls" }], status: null, draft: "", theme: "terminal" }, handlers());
    expect(el.querySelector(".modal__reply-body")?.textContent).toBe("No reply yet.");
  });

  it("says Loading until the first history read lands, then No reply yet", async () => {
    let answer!: (t: Turn[]) => void;
    invoke.mockImplementation((cmd: string) => (cmd === "session_history" ? new Promise<Turn[]>((r) => { answer = r; }) : Promise.resolve(null)));
    setViewerTheme("terminal");
    const opening = openModal(native);
    await flush();
    expect(host().querySelector(".modal__reply-body")?.textContent).toBe("Loading…");
    answer([{ kind: "user", text: "x" }]);
    await opening;
    await flush();
    expect(host().querySelector(".modal__reply-body")?.textContent).toBe("No reply yet.");
    closeModal();
  });

  it("a failed history read keeps the reply on screen", async () => {
    let fail = false;
    invoke.mockImplementation((cmd: string) => (cmd === "session_history" ? (fail ? Promise.reject(new Error("gone")) : Promise.resolve(turns)) : Promise.resolve(null)));
    setViewerTheme("terminal");
    await openModal(native);
    await flush();
    expect(host().querySelector(".modal__reply .md")?.textContent?.trim()).toBe("hello");
    fail = true;
    refreshModal([{ ...native, state: "working", stateSince: 5 }]);
    await flush();
    expect(host().querySelector(".modal__reply .md")?.textContent?.trim()).toBe("hello");
    closeModal();
  });

  it("a new reply makes its images be asked for again", async () => {
    let said: Turn[] = [{ kind: "assistant", text: "![c](/chart.png)" }];
    invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "session_history" ? said : cmd === "session_image" ? { url: "data:image/png;base64,AAAA" } : null));
    setViewerTheme("terminal");
    await openModal(native);
    await flush();
    const asked = () => invoke.mock.calls.filter((c) => c[0] === "session_image").length;
    expect(asked()).toBe(1);
    said = [...said, { kind: "assistant", text: "Redrawn: ![c](/chart.png)" }];
    refreshModal([{ ...native, state: "working", stateSince: 5 }]);
    await flush();
    expect(asked()).toBe(2);
    closeModal();
  });

  it("the fold button takes no focus from the terminal", () => {
    const el = renderModal({ card: native, turns, status: null, draft: "", theme: "terminal" }, handlers());
    const fold = el.querySelector<HTMLButtonElement>(".modal__reply-fold")!;
    const down = new PointerEvent("pointerdown", { bubbles: true, cancelable: true });
    fold.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
  });

  it("the reply's links open in the browser", () => {
    const h = handlers();
    const el = renderModal({ card: native, turns: [{ kind: "assistant", text: "[pr](https://github.com/o/r/pull/1)" }], status: null, draft: "", theme: "terminal" }, h);
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    el.querySelector(".modal__reply a")!.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(h.onOpenLink).toHaveBeenCalledWith("https://github.com/o/r/pull/1");
  });

  it("the reply panel takes at most 40% of the panel and scrolls inside", () => {
    expect(css(".modal__reply")).toMatchObject({ "max-height": "40%", flex: "none" });
    expect(css(".modal__reply-body")).toMatchObject({ flex: "1", "overflow-y": "auto", "min-height": "0" });
  });

  it("the open reply panel keeps one height, so a new reply never resizes the terminal; only a fold does", () => {
    // A height that followed the reply would change the terminal's rows, and each change resizes the session.
    expect(css(".modal__reply")).toMatchObject({ height: "40%" });
    expect(css(".modal__reply--folded")).toMatchObject({ height: "auto" });
    const short = renderModal({ card: native, turns: [{ kind: "assistant", text: "ok" }], status: null, draft: "", theme: "terminal" }, handlers());
    expect(short.querySelector(".modal__reply")?.className).toBe("modal__reply");
    const folded = renderModal({ card: native, turns, status: null, draft: "", theme: "terminal", replyFolded: true }, handlers());
    expect(folded.querySelector(".modal__reply")?.className).toBe("modal__reply modal__reply--folded");
  });

  it("folding hides the body and is remembered", async () => {
    const h = { ...handlers(), onToggleReply: vi.fn() };
    const el = renderModal({ card: native, turns, status: null, draft: "", theme: "terminal", replyFolded: true }, h);
    expect(el.querySelector(".modal__reply-title")?.textContent).toBe("Latest reply");
    const fold = el.querySelector<HTMLButtonElement>(".modal__reply-fold")!;
    expect(fold.getAttribute("aria-expanded")).toBe("false");
    expect(el.querySelector(".modal__reply-body")).toBeNull();
    fold.click();
    expect(h.onToggleReply).toHaveBeenCalledTimes(1);
    const open = renderModal({ card: native, turns, status: null, draft: "", theme: "terminal" }, h);
    expect(open.querySelector(".modal__reply-fold")?.getAttribute("aria-expanded")).toBe("true");
    expect(open.querySelector(".modal__reply-body")).not.toBeNull();

    // In the open viewer the fold is kept in this Maya's storage, and a new open reads it.
    localStorage.removeItem("maya.replyPanel");
    setViewerTheme("terminal");
    try {
      await openModal(native);
      await flush();
      const liveEl = host().querySelector(".modal__live");
      host().querySelector<HTMLButtonElement>(".modal__reply-fold")!.click();
      expect(localStorage.getItem("maya.replyPanel")).toBe("folded");
      expect(host().querySelector(".modal__reply-body")).toBeNull();
      expect(host().querySelector(".modal__live")).toBe(liveEl);
      closeModal();
      await openModal(native);
      expect(host().querySelector(".modal__reply-fold")?.getAttribute("aria-expanded")).toBe("false");
      host().querySelector<HTMLButtonElement>(".modal__reply-fold")!.click();
      expect(localStorage.getItem("maya.replyPanel")).toBe("open");
      expect(host().querySelector(".modal__reply-body")).not.toBeNull();
      closeModal();
    } finally {
      localStorage.removeItem("maya.replyPanel");
      setViewerTheme("chat");
    }
  });

  it("a new reply patches the panel and keeps the terminal", async () => {
    let said: Turn[] = [{ kind: "user", text: "go" }, { kind: "assistant", text: "one" }];
    invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "session_history" ? said : null));
    setViewerTheme("terminal");
    try {
      await openModal(native);
      await flush();
      const liveEl = host().querySelector(".modal__live");
      const reply = host().querySelector(".modal__reply");
      expect(reply?.querySelector(".md")?.textContent?.trim()).toBe("one");
      said = [...said, { kind: "user", text: "more" }, { kind: "assistant", text: "**two**" }];
      refreshModal([{ ...native, state: "idle", stateSince: 9 }]);
      await flush();
      expect(host().querySelector(".modal__reply strong")?.textContent).toBe("two");
      // Patched in place: the panel and the terminal's element are the ones already on screen.
      expect(host().querySelector(".modal__reply")).toBe(reply);
      expect(host().querySelector(".modal__live")).toBe(liveEl);
      expect(liveEl?.isConnected).toBe(true);
      expect(live.mounts).toHaveLength(1);
      expect(live.mounts[0].dispose).not.toHaveBeenCalled();
      closeModal();
    } finally {
      setViewerTheme("chat");
    }
  });

  it("a reply panel new to a patch goes in before the terminal, and one gone is taken out", () => {
    const root = renderModal({ card: native, turns, status: null, draft: "", theme: "terminal" }, handlers());
    const liveEl = root.querySelector(".modal__live")!;
    root.querySelector(".modal__reply")!.remove();
    patchModal(root, renderModal({ card: native, turns, status: null, draft: "", theme: "terminal" }, handlers()));
    expect(liveEl.previousElementSibling?.className).toBe("modal__reply");
    expect(root.querySelector(".modal__live")).toBe(liveEl);
    const fresh = renderModal({ card: native, turns, status: null, draft: "", theme: "terminal" }, handlers());
    fresh.querySelector(".modal__reply")!.remove();
    patchModal(root, fresh);
    expect(root.querySelector(".modal__reply")).toBeNull();
    expect(root.querySelector(".modal__live")).toBe(liveEl);
  });

  it("a Native card in the chat look mounts nothing", async () => {
    setViewerTheme("chat");
    await openModal(native);
    expect(live.mounts).toHaveLength(0);
    closeModal();
  });

  it("a remote card is live only when it says so", () => {
    expect(isLive({ ...native, machine: "desk", live: true }, "terminal")).toBe(true);
    expect(isLive({ ...native, machine: "desk", live: true }, "chat")).toBe(false);
    expect(isLive({ ...native, machine: "desk" }, "terminal")).toBe(false);
    expect(isLive({ ...native, machine: "desk", live: false }, "terminal")).toBe(false);
    expect(isLive({ ...base, machine: "desk", live: true }, "terminal")).toBe(false);
    expect(isLive(native, "terminal")).toBe(true);
  });

  it("a remote live card in the terminal look is a live terminal that scrolls sideways", () => {
    const el = renderModal({ card: { ...native, machine: "desk", live: true }, turns, status: null, draft: "", theme: "terminal" }, handlers());
    expect(el.querySelector(".modal__live")?.classList.contains("modal__live--remote")).toBe(true);
    expect(el.querySelector(".modal__history")).toBeNull();
    // Past the smallest font it scrolls either way, the terminal at its own size.
    expect(css(".modal__live--remote")).toMatchObject({ overflow: "auto" });
    expect(css(".modal__live--remote .xterm")).toMatchObject({ width: "max-content", height: "auto" });
    // The desktop has no extra keys.
    expect(el.querySelector(".modal__keys")).toBeNull();
  });

  it("a remote live card asking in its terminal says to switch to the terminal look", () => {
    const card = { ...base, native: true, machine: "desk", live: true, state: "awaiting" as const, awaiting: { kind: "permission" as const, detail: "Run ls?", questions: [] } };
    const banner = (c: Card) => renderModal({ card: c, turns, status: null, draft: "", theme: "chat" }, handlers()).querySelector(".modal__banner")?.textContent;
    expect(banner(card)).toBe("This session is waiting for a decision in its terminal. Switch to the terminal look to answer it.");
    expect(banner({ ...card, live: false })).toBe("This session is waiting for a decision on desk. Answer it there before replying.");
  });

  it("opening a remote live card mounts its terminal by session id", async () => {
    setViewerTheme("terminal");
    await openModal({ ...native, machine: "desk", live: true });
    await flush();
    expect(live.mounts.map((m) => [m.session, m.remote, m.pid])).toEqual([["n1", true, undefined]]);
    expect(live.mounts[0].opts.sessionId).toBe("n1");
    closeModal();
    setViewerTheme("chat");
  });

  it("mountLater hands the terminal its options, and replies given before it loads reach it once it mounts", async () => {
    const el = document.createElement("div");
    document.body.append(el);
    const handle = mountLater(el, { pid: 3 }, { sessionId: "s", format: true });
    // Known before the terminal's code loads: the phone's Raw key follows it.
    expect(handle.formats).toBe(true);
    const reply = { id: "u1:0", text: "**hi**", cwd: "/p", agent: "claude" as const };
    handle.addReplies([reply]);
    await flush();
    const m = live.mounts[live.mounts.length - 1];
    expect(m.opts).toEqual({ sessionId: "s", format: true });
    expect(m.addReplies).toHaveBeenCalledWith([reply]);
    handle.addReplies([{ ...reply, id: "u2:0" }]);
    expect(m.addReplies).toHaveBeenLastCalledWith([{ ...reply, id: "u2:0" }]);
    handle.toggleRaw();
    expect(m.toggleRaw).toHaveBeenCalledTimes(1);
    handle.dispose();
    el.remove();

    // A terminal that does not format keeps nothing for later.
    const plainEl = document.createElement("div");
    document.body.append(plainEl);
    const plain = mountLater(plainEl, { pid: 4 }, { format: false });
    expect(plain.formats).toBe(false);
    plain.addReplies([reply]);
    await flush();
    const p = live.mounts[live.mounts.length - 1];
    expect(p.opts).toEqual({ format: false });
    expect(p.addReplies).not.toHaveBeenCalled();
    plain.dispose();
    plainEl.remove();
  });

  it("the phone's live viewer shows the extra keys and they type", async () => {
    setComposerOptions({ terminalKeys: true });
    try {
      setViewerTheme("terminal");
      await openModal({ ...native, machine: "desk", live: true });
      await flush();
      const panel = host().querySelector(".modal__panel")!;
      expect([...panel.children].map((c) => c.className)).toEqual(["modal__head", "modal__reply", "modal__live modal__live--remote", "modal__keys", "modal__statusline modal__statusline--foot"]);
      const buttons = [...host().querySelectorAll<HTMLButtonElement>(".modal__keys button")];
      expect(buttons.map((b) => b.textContent)).toEqual(["Esc", "Tab", "Ctrl+C", "←", "↑", "↓", "→", "Raw"]);
      // Raw shows only over a terminal that formats Claude's replies; this one does.
      expect(live.mounts[0].formats).toBe(true);
      expect(buttons.filter((b) => b.hidden)).toEqual([]);
      // Pressing a key keeps the terminal's focus, so the keyboard stays up.
      const down = new PointerEvent("pointerdown", { bubbles: true, cancelable: true });
      buttons[2].dispatchEvent(down);
      expect(down.defaultPrevented).toBe(true);
      buttons[2].click();
      expect(live.mounts[0].press).toHaveBeenCalledWith("ctrl-c");
      // A repaint keeps the row, and its keys still type.
      refreshModal([{ ...native, machine: "desk", live: true, state: "working", stateSince: 5 }]);
      await flush();
      host().querySelectorAll<HTMLButtonElement>(".modal__keys button")[0].click();
      expect(live.mounts[0].press).toHaveBeenLastCalledWith("esc");
      expect(host().querySelector<HTMLButtonElement>('.modal__keys [data-key="raw"]')!.hidden).toBe(false);
      expect(live.mounts).toHaveLength(1);
      closeModal();
      // Only a live viewer has them.
      setViewerTheme("chat");
      await openModal({ ...native, machine: "desk", live: true });
      expect(host().querySelector(".modal__keys")).toBeNull();
      closeModal();
    } finally {
      setComposerOptions({ terminalKeys: false });
      setViewerTheme("chat");
    }
    expect(css(".modal__keys")).toMatchObject({ display: "flex", "overflow-x": "auto" });
  });

  describe("feeding the terminal its session's replies", () => {
    const r = (id: string) => ({ id, text: `text ${id}`, cwd: "/x" });
    const asked = () => invoke.mock.calls.filter((c) => c[0] === "session_replies").map((c) => c[1]);
    let answer: (cmd: string, args?: unknown) => unknown;
    beforeEach(() => {
      answer = () => [r("u1:0"), r("u1:1")];
      invoke.mockImplementation((cmd: string, args?: unknown) => (cmd === "session_history" ? Promise.resolve(turns) : cmd === "session_replies" ? Promise.resolve(answer(cmd, args)) : Promise.resolve(null)));
      setViewerTheme("terminal");
    });
    afterEach(async () => {
      closeModal();
      setViewerTheme("chat");
      const { setFormatTerminalReplies } = await import("./modal");
      setFormatTerminalReplies(true);
    });

    it("fetches_replies_when_the_terminal_mounts", async () => {
      await openModal(native);
      await flush();
      expect(asked()[0]).toEqual({ sessionId: "n1", after: null });
      expect(live.mounts[0].opts).toMatchObject({ sessionId: "n1", format: true });
      expect(live.mounts[0].addReplies).toHaveBeenCalledWith([r("u1:0"), r("u1:1")]);
    });

    it("refetches_after_the_last_reply", async () => {
      await openModal(native);
      await flush();
      answer = () => [r("u2:0")];
      refreshModal([{ ...native, state: "working", stateSince: 9 }]);
      await flush();
      expect(asked()[asked().length - 1]).toEqual({ sessionId: "n1", after: "u1:1" });
      expect(live.mounts[0].addReplies).toHaveBeenLastCalledWith([r("u2:0")]);
      // Nothing new keeps the cursor where it was.
      answer = () => [];
      refreshModal([{ ...native, state: "idle", stateSince: 10 }]);
      await flush();
      refreshModal([{ ...native, state: "working", stateSince: 11 }]);
      await flush();
      expect(asked()[asked().length - 1]).toEqual({ sessionId: "n1", after: "u2:0" });
    });

    it("no_fetch_for_codex_or_with_the_setting_off", async () => {
      await openModal({ ...native, harness: "codex" });
      await flush();
      expect(live.mounts[0].opts.format).toBe(false);
      closeModal();
      const { setFormatTerminalReplies } = await import("./modal");
      setFormatTerminalReplies(false);
      await openModal(native);
      await flush();
      expect(live.mounts[1].opts.format).toBe(false);
      refreshModal([{ ...native, state: "working", stateSince: 9 }]);
      await flush();
      expect(asked()).toEqual([]);
    });

    it("old_session_replies_never_reach_a_new_session", async () => {
      let release: (v: unknown) => void = () => {};
      const first = new Promise((res) => (release = res));
      let calls = 0;
      answer = () => (calls++ === 0 ? first : [r("v1:0")]);
      await openModal(native);
      await flush();
      closeModal();
      await openModal({ ...native, sessionId: "n2", pid: 43 });
      await flush();
      release([r("old:0")]);
      await flush();
      expect(asked().slice(0, 2)).toEqual([
        { sessionId: "n1", after: null },
        { sessionId: "n2", after: null },
      ]);
      expect(asked().filter((a) => (a as { sessionId: string }).sessionId === "n1")).toHaveLength(1);
      expect(live.mounts[0].addReplies).not.toHaveBeenCalled();
      expect(live.mounts[1].addReplies).toHaveBeenCalledWith([r("v1:0")]);
    });

    it("a_failed_fetch_changes_nothing_and_retries", async () => {
      let fail = true;
      answer = () => (fail ? Promise.reject(new Error("timeout")) : [r("u1:0")]);
      await openModal(native);
      await flush();
      expect(live.mounts[0].addReplies).not.toHaveBeenCalled();
      expect(host().querySelector(".modal__status--error, .modal__banner")).toBeNull();
      fail = false;
      refreshModal([{ ...native, state: "working", stateSince: 9 }]);
      await flush();
      expect(asked().slice(0, 2)).toEqual([
        { sessionId: "n1", after: null },
        { sessionId: "n1", after: null },
      ]);
      expect(live.mounts[0].addReplies).toHaveBeenCalledWith([r("u1:0")]);
    });

    it("asks again for replies it was too busy to fetch, with the cursor as it stands", async () => {
      for (const rejects of [false, true]) {
        let release: (v: unknown) => void = () => {};
        let fail: (e: unknown) => void = () => {};
        const first = new Promise((res, rej) => ((release = res), (fail = rej)));
        let calls = 0;
        answer = () => (calls++ === 0 ? first : []);
        invoke.mockClear();
        await openModal(native);
        await flush();
        expect(asked()).toHaveLength(1);
        refreshModal([{ ...native, state: "working", stateSince: 9 }]);
        await flush();
        expect(asked()).toHaveLength(1);
        if (rejects) fail(new Error("timeout"));
        else release([r("u1:0"), r("u1:1")]);
        await flush();
        expect(asked()[1]).toEqual({ sessionId: "n1", after: rejects ? null : "u1:1" });
        closeModal();
      }
    });

    it("shows the phone's Raw key only over a terminal that formats", async () => {
      setComposerOptions({ terminalKeys: true });
      try {
        const raw = () => host().querySelector<HTMLButtonElement>('.modal__keys [data-key="raw"]')!;
        await openModal({ ...native, machine: "desk", live: true });
        await flush();
        expect(raw().hidden).toBe(false);
        closeModal();
        await openModal({ ...native, machine: "desk", live: true, harness: "codex" });
        await flush();
        expect(raw().hidden).toBe(true);
        closeModal();
        const { setFormatTerminalReplies } = await import("./modal");
        setFormatTerminalReplies(false);
        await openModal({ ...native, machine: "desk", live: true });
        await flush();
        expect(raw().hidden).toBe(true);
      } finally {
        setComposerOptions({ terminalKeys: false });
      }
    });
  });

  it("Escape inside the live terminal does not close the viewer", async () => {
    setViewerTheme("terminal");
    await openModal(native);
    const inside = document.createElement("textarea");
    host().querySelector(".modal__live")!.append(inside);
    key(inside, "Escape");
    expect(host().querySelector(".modal")).not.toBeNull();
    key(document.body, "Escape");
    expect(host().querySelector(".modal")).toBeNull();
    setViewerTheme("chat");
  });
});

describe("the viewer of a Native session with no card yet", () => {
  const flush = () => new Promise((r) => setTimeout(r, 0));
  const host = () => document.getElementById("modal-host")!;
  beforeEach(() => {
    closeModal();
    document.body.innerHTML = '<div id="modal-host"></div>';
    live.mounts.length = 0;
  });

  it("shows the folder and the live terminal, without a card's controls", () => {
    const onClose = vi.fn();
    const root = renderTermViewer("/x/dev/eye", onClose);
    expect(root.querySelector(".modal__title")?.textContent).toBe("eye");
    expect(root.classList.contains("modal--terminal")).toBe(true);
    expect(root.querySelector(".modal__live")).not.toBeNull();
    for (const sel of [".modal__theme", ".modal__state", ".modal__composer", ".modal__statusline", ".modal__harness"]) expect(root.querySelector(sel)).toBeNull();
    root.querySelector<HTMLButtonElement>(".modal__close")!.click();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("closing the viewer before the terminal's code has loaded mounts nothing", async () => {
    openTermViewer(9, "/x/dev/eye");
    closeModal();
    await flush();
    expect(live.mounts).toHaveLength(0);
  });

  it("mounts the terminal by its id, and closing or opening a card disposes it", async () => {
    openTermViewer(9, "C:\\work\\eye");
    await flush();
    expect(host().querySelector(".modal__title")?.textContent).toBe("eye");
    expect(live.mounts.map((m) => [m.term, m.pid])).toEqual([[9, undefined]]);
    // A session with no card yet has no harness: its terminal never formats.
    expect(live.mounts[0].opts.format).toBe(false);
    expect(live.mounts[0].host).toBe(host().querySelector(".modal__live"));
    expect(live.mounts[0].focus).toHaveBeenCalled();
    // Escape inside the terminal is the program's.
    live.mounts[0].host.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(live.mounts[0].dispose).not.toHaveBeenCalled();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(live.mounts[0].dispose).toHaveBeenCalledTimes(1);
    expect(host().childElementCount).toBe(0);

    openTermViewer(9, "/x/dev/eye");
    await flush();
    invoke.mockResolvedValue([]);
    await openModal(base);
    expect(live.mounts[1].dispose).toHaveBeenCalledTimes(1);
    expect(host().querySelector(".modal__title")?.textContent).toBe("eye-1");
    closeModal();
  });
});

describe("the viewer's buttons wait with a spinner", () => {
  const flush = () => new Promise((r) => setTimeout(r, 0));
  const host = () => document.getElementById("modal-host")!;
  const calls = (cmd: string) => invoke.mock.calls.filter(([c]) => c === cmd);
  const names = (root: ParentNode) => [...root.querySelectorAll<HTMLElement>("[data-pending]")].map((e) => e.getAttribute("data-pending"));

  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div>';
    invoke.mockReset();
    invoke.mockImplementation((cmd: string) => Promise.resolve(cmd === "session_history" ? [] : null));
  });

  it("names each button by what it does and the session", () => {
    const full: Card = { ...base, sessionId: "v1", state: "working", stateSince: 0, pr: { number: 12, url: "u", state: "open" }, context: { used: 160_000, window: 200_000, percent: 80 } };
    const root = renderModal({ card: full, turns: [], status: null, draft: "" }, handlers());
    const by = (sel: string) => root.querySelector(sel)?.getAttribute("data-pending");
    expect(by("button[data-action=pr]")).toBe("viewer-pr:v1");
    expect(by("button[data-action=compact]")).toBe("viewer-compact:v1");
    expect(by("button[data-action=stop]")).toBe("viewer-stop:v1");
    expect(by("button[data-action=send]")).toBe("viewer-send:v1");
    expect(by("button[data-action=cycle-mode]")).toBe("viewer-mode:v1");
    const ask = renderModal({ card: { ...asking, sessionId: "v2" }, turns: [], status: null, draft: "" }, handlers());
    expect(ask.querySelector("button[data-action=own]")?.getAttribute("data-pending")).toBe("viewer-pick:v2:0:own");
    expect(ask.querySelector("button[data-action=stop]")?.getAttribute("data-pending")).toBe("viewer-stop:v2");
    const multi: Card = { ...asking, sessionId: "v3", awaiting: { kind: "question", detail: "Q?", questions: [{ question: "Q?", header: "H", multiSelect: true, options: [{ label: "A", description: "" }] }] } };
    expect(renderModal({ card: multi, turns: [], status: null, draft: "" }, handlers()).querySelector("button[data-action=options]")?.getAttribute("data-pending")).toBe("viewer-pick-ticks:v3:0");
  });

  it("names the Apply button and the Open terminal button", () => {
    const waiting: Card = { ...base, sessionId: "v4", state: "awaiting", stateSince: 5000, awaiting: { kind: "permission", detail: "ok?", questions: [] } };
    const root = renderModal({ card: waiting, turns: [], status: null, draft: "", agent: { harness: "claude-code", models: [{ id: "m", label: "M", efforts: [] }], efforts: [], modes: [] } }, handlers());
    expect(names(root)).toContain("viewer-terminal:v4");
    expect(names(root)).toContain("viewer-apply:v4");
  });

  it("marks the Send button after paint while send_reply runs, and sends once for two clicks", async () => {
    let done!: (v: null) => void;
    invoke.mockImplementation((cmd: string) => (cmd === "send_reply" ? new Promise((r) => { done = r; }) : Promise.resolve(cmd === "session_history" ? [] : null)));
    await openModal({ ...base, sessionId: "v5" });
    host().querySelector<HTMLTextAreaElement>(".modal__input")!.value = "hello";
    const send = () => host().querySelector<HTMLButtonElement>(".modal__composer button[data-action=send]")!;
    send().click();
    send().click();
    await flush();
    expect(calls("send_reply")).toHaveLength(1);
    await new Promise((r) => setTimeout(r, 250));
    expect(send().classList.contains("is-pending")).toBe(true);
    done(null);
    await new Promise((r) => setTimeout(r, 600));
    expect(send().classList.contains("is-pending")).toBe(false);
    closeModal();
  });

  it("keeps a choice made while Apply runs, and sends it with the next Apply", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "setInterval", "clearTimeout", "clearInterval", "Date"] });
    try {
      const finish: (() => void)[] = [];
      invoke.mockImplementation((cmd: string) => {
        if (cmd === "set_session_option") return new Promise<void>((res) => finish.push(() => res()));
        return Promise.resolve(cmd === "session_history" ? [] : null);
      });
      await openModal({ ...base, sessionId: "v7" });
      await vi.advanceTimersByTimeAsync(0);
      const sel = (n: string) => host().querySelector<HTMLSelectElement>(`.modal__tweaks select[name=${n}]`)!;
      const apply = () => host().querySelector<HTMLButtonElement>(".modal__tweaks [data-action=apply]")!;
      const pick = (n: string) => {
        const s = sel(n);
        s.value = s.options[1].value;
        s.dispatchEvent(new Event("change", { bubbles: true }));
        return s.value;
      };
      const sent = () => calls("set_session_option").map(([, a]) => a as { setting: string; value: string });
      const model = pick("model");
      apply().click();
      await vi.advanceTimersByTimeAsync(300);
      expect(apply().classList.contains("is-pending")).toBe(true);
      const effort = pick("effort");
      expect(apply().disabled).toBe(true);
      apply().click();
      await vi.advanceTimersByTimeAsync(0);
      expect(sent()).toEqual([expect.objectContaining({ setting: "model", value: model })]);
      expect(sel("effort").value).toBe(effort);
      finish.shift()!();
      await vi.advanceTimersByTimeAsync(1000);
      expect(apply().classList.contains("is-pending")).toBe(false);
      expect(apply().disabled).toBe(false);
      apply().click();
      await vi.advanceTimersByTimeAsync(0);
      expect(sent()).toEqual([expect.objectContaining({ setting: "model", value: model }), expect.objectContaining({ setting: "effort", value: effort })]);
      finish.shift()!();
      await vi.advanceTimersByTimeAsync(1000);
    } finally {
      closeModal();
      vi.useRealTimers();
    }
  });

  it("names an option row and marks it while its answer is sent", async () => {
    let done!: (v: null) => void;
    invoke.mockImplementation((cmd: string) => (cmd === "answer_session" || cmd === "answer_question" ? new Promise((r) => { done = r; }) : Promise.resolve(cmd === "session_history" ? [] : null)));
    await openModal({ ...asking, sessionId: "v6", stateSince: Date.now() - 5000 });
    const row = () => host().querySelector<HTMLElement>(".menu__row[data-pick=option]")!;
    expect(row().getAttribute("data-pending")).toBe("viewer-pick:v6:0:0");
    expect(host().querySelector(".menu__row[data-pick=chat]")?.getAttribute("data-pending")).toBe("viewer-pick:v6:0:chat");
    row().click();
    await new Promise((r) => setTimeout(r, 250));
    expect(row().classList.contains("is-pending")).toBe(true);
    done?.(null);
    closeModal();
  });
});

describe("renaming a session in the viewer", () => {
  const host = () => document.getElementById("modal-host")!;
  const title = () => host().querySelector(".modal__title")?.textContent;
  const card: Card = { ...base, sessionId: "rn1", name: "old-name" };
  let finish!: (v: null) => void;
  let fail!: (e: unknown) => void;

  async function submit(name: string): Promise<void> {
    host().querySelector<HTMLElement>(".modal__title")!.click();
    const input = host().querySelector<HTMLInputElement>("input.modal__title-input")!;
    input.value = name;
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await vi.advanceTimersByTimeAsync(0);
  }

  beforeEach(async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "setInterval", "clearTimeout", "clearInterval", "Date"] });
    document.body.innerHTML = '<div id="modal-host"></div>';
    invoke.mockReset();
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "rename_session") return new Promise((res, rej) => { finish = res; fail = rej; });
      return Promise.resolve(cmd === "session_history" ? [] : null);
    });
    await openModal(card);
    await vi.advanceTimersByTimeAsync(0);
  });

  afterEach(() => {
    closeModal();
    vi.useRealTimers();
  });

  it("shows the new name at once", async () => {
    await submit("new-name");
    expect(title()).toBe("new-name");
  });

  it("keeps the new name over a stale card", async () => {
    await submit("new-name");
    refreshModal([{ ...card, stateSince: 99, state: "working" }]);
    await vi.advanceTimersByTimeAsync(0);
    expect(title()).toBe("new-name");
  });

  it("drops the hold when the board catches up or after 10 s", async () => {
    await submit("new-name");
    refreshModal([{ ...card, name: "new-name" }]);
    await vi.advanceTimersByTimeAsync(0);
    refreshModal([{ ...card, name: "newer" }]);
    await vi.advanceTimersByTimeAsync(0);
    expect(title()).toBe("newer");
    await submit("again");
    expect(title()).toBe("again");
    await vi.advanceTimersByTimeAsync(10_000);
    expect(title()).toBe("newer");
  });

  it("puts the name back on failure", async () => {
    await submit("new-name");
    fail("rename refused");
    await vi.advanceTimersByTimeAsync(0);
    expect(title()).toBe("old-name");
    expect(host().querySelector(".modal__status")?.textContent).toContain("rename refused");
  });

  it("keeps the success status", async () => {
    await submit("new-name");
    finish(null);
    await vi.advanceTimersByTimeAsync(0);
    expect(host().querySelector(".modal__status")?.textContent).toContain("Renamed to new-name");
  });
});

describe("formatting terminal replies", () => {
  it("is on until set off", async () => {
    const { formatsTerminalReplies, setFormatTerminalReplies } = await import("./modal");
    expect(formatsTerminalReplies()).toBe(true);
    setFormatTerminalReplies(false);
    expect(formatsTerminalReplies()).toBe(false);
    setFormatTerminalReplies(true);
    expect(formatsTerminalReplies()).toBe(true);
  });
});
