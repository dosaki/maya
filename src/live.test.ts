import { beforeEach, describe, expect, it, vi } from "vitest";

const { FakeTerminal, FakeFit, FakeChannel } = vi.hoisted(() => {
  /** The fake xterm the tests drive: it records what was written and done to it. */
  class FakeTerminal {
    static last: FakeTerminal | null = null;
    options: Record<string, unknown>;
    rows = 24;
    cols = 80;
    calls: string[] = [];
    written: Uint8Array[] = [];
    text: string[] = [];
    dataListener: ((d: string) => void) | null = null;
    keyHandler: ((ev: KeyboardEvent) => boolean) | null = null;
    selection = "";
    pasted: string[] = [];
    disposed = false;
    modes = { applicationCursorKeysMode: false };
    element: HTMLElement | undefined = undefined;
    buffer = { active: { cursorY: 0 } };
    constructor(options: Record<string, unknown>) {
      this.options = options;
      FakeTerminal.last = this;
    }
    loadAddon(addon: { activate(t: FakeTerminal): void }) {
      addon.activate(this);
    }
    open(host: HTMLElement) {
      this.calls.push(`open ${host.className}`);
    }
    resize(cols: number, rows: number) {
      this.calls.push(`resize ${rows}x${cols}`);
      this.rows = rows;
      this.cols = cols;
    }
    reset() {
      this.calls.push("reset");
    }
    /** Callbacks of writes not parsed yet: xterm parses writes later, but resizes at once. */
    unparsed: (() => void)[] = [];
    write(data: string | Uint8Array, parsed?: () => void) {
      if (parsed) this.unparsed.push(parsed);
      if (typeof data === "string") {
        this.calls.push(`write ${data}`);
        this.text.push(data);
      } else {
        const s = new TextDecoder().decode(data);
        this.calls.push(`write ${s}`);
        this.written.push(data);
        this.text.push(s);
      }
    }
    /** Finishes parsing what was written so far. */
    parse() {
      const done = this.unparsed;
      this.unparsed = [];
      for (const f of done) f();
    }
    onData(f: (d: string) => void) {
      this.dataListener = f;
      return { dispose() {} };
    }
    onBinary() {
      return { dispose() {} };
    }
    attachCustomKeyEventHandler(f: (ev: KeyboardEvent) => boolean) {
      this.keyHandler = f;
    }
    selectionListener: (() => void) | null = null;
    onSelectionChange(f: () => void) {
      this.selectionListener = f;
      return { dispose() {} };
    }
    hasSelection() {
      return this.selection !== "";
    }
    getSelection() {
      return this.selection;
    }
    paste(s: string) {
      this.pasted.push(s);
    }
    focus() {
      this.calls.push("focus");
    }
    clearSelection() {
      this.selection = "";
    }
    dispose() {
      this.disposed = true;
    }
  }

  /** The fake fit add-on: fit() resizes its terminal to `proposed`. */
  class FakeFit {
    static proposed = { rows: 40, cols: 120 };
    term: FakeTerminal | null = null;
    activate(t: FakeTerminal) {
      this.term = t;
    }
    fit() {
      const { rows, cols } = FakeFit.proposed;
      if (this.term && (this.term.rows !== rows || this.term.cols !== cols)) this.term.resize(cols, rows);
    }
    dispose() {}
  }

  class FakeChannel<T> {
    static last: FakeChannel<unknown> | null = null;
    onmessage: (m: T) => void = () => {};
    constructor() {
      FakeChannel.last = this as FakeChannel<unknown>;
    }
  }

  return { FakeTerminal, FakeFit, FakeChannel };
});

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args), Channel: FakeChannel }));
vi.mock("@xterm/xterm", () => ({ Terminal: FakeTerminal }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: FakeFit }));
const platform = vi.hoisted(() => ({ mac: false, windows: false }));
vi.mock("./platform", () => ({ isMac: () => platform.mac, isWindows: () => platform.windows }));
/** The swap the live terminal attaches: `attach` records its terminal and options and hands back spies. */
type SwapSpies = { addReply: ReturnType<typeof vi.fn>; setRaw: ReturnType<typeof vi.fn>; clear: ReturnType<typeof vi.fn>; dispose: ReturnType<typeof vi.fn> };
const swap = vi.hoisted(() => ({ attach: vi.fn(), coverSelection: vi.fn((_root: HTMLElement) => ""), handle: null as SwapSpies | null }));
vi.mock("@mdterm/swap", () => ({ attach: (...args: unknown[]) => swap.attach(...args), coverSelection: (root: HTMLElement) => swap.coverSelection(root) }));
const sessionImageUrl = vi.fn((_session: string, link: string) => Promise.resolve(`data:${link}`));
vi.mock("./images", () => ({ sessionImageUrl: (session: string, link: string) => sessionImageUrl(session, link) }));

let observed: (() => void) | null = null;
class FakeObserver {
  constructor(cb: () => void) {
    observed = cb;
  }
  observe() {}
  disconnect() {
    observed = null;
  }
}
vi.stubGlobal("ResizeObserver", FakeObserver);

import { EXTRA_KEYS, LIGHT_ANSI, REATTACH_MS, copyPasteKey, fitFont, fitFontHeight, keyBytes, mountLive, rawKey } from "./live";

beforeEach(() => {
  swap.attach.mockReset();
  swap.attach.mockImplementation(() => {
    FakeTerminal.last?.calls.push("swap attach");
    swap.handle = { addReply: vi.fn(), setRaw: vi.fn(), clear: vi.fn(), dispose: vi.fn() };
    return swap.handle;
  });
  swap.handle = null;
  swap.coverSelection.mockReset();
  swap.coverSelection.mockReturnValue("");
  sessionImageUrl.mockClear();
});

const flush = () => new Promise((r) => setTimeout(r, 0));
const attached = { term: 7, viewer: 1, snapshot: "aGk=", rows: 40, cols: 120 };
const term = () => FakeTerminal.last!;
const channel = () => FakeChannel.last as { onmessage: (m: { kind: string; data?: string }) => void };
const calls = (cmd: string) => invoke.mock.calls.filter((c) => c[0] === cmd);

function host(): HTMLElement {
  const h = document.createElement("div");
  h.className = "modal__live";
  document.body.append(h);
  return h;
}

async function mounted() {
  invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? Promise.resolve(attached) : Promise.resolve(null)));
  const handle = mountLive(host(), { pid: 42 });
  await flush();
  term().parse();
  return handle;
}

describe("mountLive", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    invoke.mockReset();
    FakeFit.proposed = { rows: 40, cols: 120 };
    FakeTerminal.last = null;
    observed = null;
    platform.mac = false;
    platform.windows = false;
    delete document.documentElement.dataset.theme;
  });

  it("opens a terminal with 10,000 lines of scrollback", async () => {
    await mounted();
    expect(term().options.scrollback).toBe(10000);
    expect(term().calls[0]).toBe("open modal__live");
  });

  it("attaches by pid, writes the snapshot, then streamed output", async () => {
    await mounted();
    expect(calls("native_attach")).toEqual([["native_attach", { pid: 42, onFrame: channel() }]]);
    expect(term().text).toEqual(["hi"]);
    channel().onmessage({ kind: "output", data: "eA==" });
    expect(term().text).toEqual(["hi", "x"]);
    expect(term().written.every((w) => w instanceof Uint8Array)).toBe(true);
  });

  it("attaches by terminal id to a session that has no card yet", async () => {
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach_term" ? Promise.resolve(attached) : Promise.resolve(null)));
    mountLive(host(), { term: 9 });
    await flush();
    expect(calls("native_attach")).toEqual([]);
    expect(calls("native_attach_term")).toEqual([["native_attach_term", { term: 9, onFrame: channel() }]]);
    expect(term().text).toEqual(["hi"]);
  });

  it("resizes to the attached size before writing the snapshot, and fits only once it is parsed", async () => {
    FakeFit.proposed = { rows: 30, cols: 100 };
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? Promise.resolve(attached) : Promise.resolve(null)));
    mountLive(host(), { pid: 42 });
    // No fit before the snapshot is drawn: the panel's size would lay it out wrong.
    observed!();
    await flush();
    const c = term().calls;
    const sized = c.indexOf("resize 40x120");
    const snapshot = c.indexOf("write hi");
    expect(sized).toBeGreaterThan(-1);
    expect(sized).toBeLessThan(snapshot);
    // Written but not parsed yet: still at the attached size, and the program not told.
    expect(c).not.toContain("resize 30x100");
    observed!();
    expect(c).not.toContain("resize 30x100");
    expect(calls("native_resize")).toEqual([]);
    term().parse();
    await flush();
    expect(c.lastIndexOf("resize 30x100")).toBeGreaterThan(snapshot);
    expect(calls("native_resize")).toEqual([["native_resize", { term: 7, rows: 30, cols: 100 }]]);
  });

  it("queues frames that arrive before the attach resolves and writes them after the snapshot", async () => {
    let resolve: (a: typeof attached) => void = () => {};
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? new Promise((r) => (resolve = r)) : Promise.resolve(null)));
    mountLive(host(), { pid: 42 });
    channel().onmessage({ kind: "output", data: "YQ==" });
    channel().onmessage({ kind: "output", data: "Yg==" });
    expect(term().text).toEqual([]);
    resolve(attached);
    await flush();
    expect(term().text).toEqual(["hi", "a", "b"]);
  });

  it("sends typed keys as base64 to native_input", async () => {
    await mounted();
    term().dataListener!("é");
    expect(calls("native_input")).toEqual([["native_input", { term: 7, data: "w6k=" }]]);
  });

  it("resizes the terminal to the fitted size", async () => {
    await mounted();
    expect(calls("native_resize")).toEqual([]);
    FakeFit.proposed = { rows: 30, cols: 100 };
    observed!();
    await flush();
    expect(calls("native_resize")).toEqual([["native_resize", { term: 7, rows: 30, cols: 100 }]]);
    // The same size again is not sent twice.
    observed!();
    await flush();
    expect(calls("native_resize")).toHaveLength(1);
  });

  it("sends a resize only once the one before it is done, so the last size wins", async () => {
    await mounted();
    let done: () => void = () => {};
    invoke.mockImplementation((cmd: string) => (cmd === "native_resize" ? new Promise<void>((r) => (done = r)) : Promise.resolve(null)));
    FakeFit.proposed = { rows: 30, cols: 100 };
    observed!();
    FakeFit.proposed = { rows: 20, cols: 90 };
    observed!();
    await flush();
    expect(calls("native_resize")).toEqual([["native_resize", { term: 7, rows: 30, cols: 100 }]]);
    done();
    await flush();
    expect(calls("native_resize").map((c) => c[1])).toEqual([
      { term: 7, rows: 30, cols: 100 },
      { term: 7, rows: 20, cols: 90 },
    ]);
  });

  it("a local viewer ignores size frames", async () => {
    await mounted();
    channel().onmessage({ kind: "size", rows: 30, cols: 100 } as { kind: string });
    await flush();
    expect(term().calls).not.toContain("resize 30x100");
    expect(calls("native_resize")).toEqual([]);
    expect(term().text.join("")).not.toContain("[Session ended]");
    term().dataListener!("x");
    expect(calls("native_input")).toHaveLength(1);
  });

  it("shows that the session ended on an exit frame and stops sending input", async () => {
    await mounted();
    channel().onmessage({ kind: "exit" });
    expect(term().text.join("")).toContain("[Session ended]");
    term().dataListener!("x");
    expect(calls("native_input")).toEqual([]);
  });

  it("tells onEnd once when the session exits, and not after it is disposed", async () => {
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? Promise.resolve(attached) : Promise.resolve(null)));
    const onEnd = vi.fn();
    mountLive(host(), { pid: 42 }, { format: false, onEnd });
    await flush();
    channel().onmessage({ kind: "output", data: btoa("x") });
    expect(onEnd).not.toHaveBeenCalled();
    channel().onmessage({ kind: "exit" });
    channel().onmessage({ kind: "exit" });
    expect(onEnd).toHaveBeenCalledTimes(1);

    const later = vi.fn();
    const handle = mountLive(host(), { pid: 42 }, { format: false, onEnd: later });
    await flush();
    handle.dispose();
    channel().onmessage({ kind: "exit" });
    expect(later).not.toHaveBeenCalled();
  });

  it("tells onEnd of an exit queued before the attach resolves once the snapshot is drawn", async () => {
    let resolve: (a: typeof attached) => void = () => {};
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? new Promise((r) => (resolve = r)) : Promise.resolve(null)));
    const onEnd = vi.fn();
    mountLive(host(), { pid: 42 }, { format: false, onEnd });
    channel().onmessage({ kind: "exit" });
    expect(onEnd).not.toHaveBeenCalled();
    resolve(attached);
    await flush();
    expect(onEnd).toHaveBeenCalledTimes(1);
  });

  it("does not tell onEnd when it cannot attach", async () => {
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? Promise.reject("This session is not running in Maya.") : Promise.resolve(null)));
    const onEnd = vi.fn();
    mountLive(host(), { pid: 42 }, { format: false, onEnd });
    await flush();
    expect(onEnd).not.toHaveBeenCalled();
  });

  it("an exit queued before the attach resolves is shown after the snapshot", async () => {
    let resolve: (a: typeof attached) => void = () => {};
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? new Promise((r) => (resolve = r)) : Promise.resolve(null)));
    mountLive(host(), { pid: 42 });
    channel().onmessage({ kind: "exit" });
    resolve(attached);
    await flush();
    expect(term().text[0]).toBe("hi");
    expect(term().text.slice(1).join("")).toContain("[Session ended]");
  });

  it("shows why it could not attach", async () => {
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? Promise.reject("This session is not running in Maya.") : Promise.resolve(null)));
    mountLive(host(), { pid: 42 });
    await flush();
    expect(term().text.join("")).toContain("This session is not running in Maya.");
    term().dataListener!("x");
    expect(calls("native_input")).toEqual([]);
  });

  it("detaches on dispose", async () => {
    const handle = await mounted();
    handle.dispose();
    expect(calls("native_detach")).toEqual([["native_detach", { term: 7, viewer: 1 }]]);
    expect(term().disposed).toBe(true);
    expect(observed).toBeNull();
  });

  it("detaches at once when disposed before the attach resolves", async () => {
    let resolve: (a: typeof attached) => void = () => {};
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? new Promise((r) => (resolve = r)) : Promise.resolve(null)));
    const handle = mountLive(host(), { pid: 42 });
    handle.dispose();
    resolve(attached);
    await flush();
    expect(calls("native_detach")).toEqual([["native_detach", { term: 7, viewer: 1 }]]);
    expect(term().text).toEqual([]);
  });

  const clipboard = () => {
    const writeText = vi.fn(() => Promise.resolve());
    const readText = vi.fn(() => Promise.resolve("pasted"));
    Object.defineProperty(navigator, "clipboard", { value: { writeText, readText }, configurable: true });
    return { writeText, readText };
  };
  const press = (key: string, mods: Partial<KeyboardEventInit>) => {
    const ev = new KeyboardEvent("keydown", { key, cancelable: true, ...mods });
    return { kept: term().keyHandler!(ev), prevented: ev.defaultPrevented };
  };

  it("on macOS copies the selection on Cmd+C and leaves Cmd+V to the webview's own paste, which xterm takes", async () => {
    platform.mac = true;
    const { writeText, readText } = clipboard();
    await mounted();
    term().selection = "chosen";
    expect(press("c", { metaKey: true })).toEqual({ kept: false, prevented: true });
    expect(writeText).toHaveBeenCalledWith("chosen");
    // Not prevented: the native paste event reaches xterm's textarea, with no WebKit Paste prompt.
    expect(press("v", { metaKey: true })).toEqual({ kept: false, prevented: false });
    await flush();
    expect(readText).not.toHaveBeenCalled();
    expect(term().pasted).toEqual([]);
    expect(press("a", {}).kept).toBe(true);
  });

  it("elsewhere copies on Ctrl+Shift+C and pastes the clipboard on Ctrl+Shift+V; Ctrl+V is the program's", async () => {
    const { writeText, readText } = clipboard();
    await mounted();
    term().selection = "chosen";
    expect(press("C", { ctrlKey: true, shiftKey: true })).toEqual({ kept: false, prevented: true });
    expect(writeText).toHaveBeenCalledWith("chosen");
    expect(press("V", { ctrlKey: true, shiftKey: true })).toEqual({ kept: false, prevented: true });
    await flush();
    expect(readText).toHaveBeenCalled();
    expect(term().pasted).toEqual(["pasted"]);
    expect(press("v", { ctrlKey: true }).kept).toBe(true);
  });

  it("on Windows copies on Ctrl+C while text is selected, once, and pastes on Ctrl+V", async () => {
    platform.windows = true;
    const { writeText, readText } = clipboard();
    await mounted();
    // Nothing selected: Ctrl+C is the program's interrupt.
    expect(press("c", { ctrlKey: true }).kept).toBe(true);
    term().selection = "chosen";
    expect(press("c", { ctrlKey: true })).toEqual({ kept: false, prevented: true });
    expect(writeText).toHaveBeenCalledWith("chosen");
    // The copy drops the selection, so the next Ctrl+C reaches the program.
    expect(term().selection).toBe("");
    expect(press("c", { ctrlKey: true }).kept).toBe(true);
    expect(press("v", { ctrlKey: true })).toEqual({ kept: false, prevented: true });
    await flush();
    expect(readText).toHaveBeenCalled();
    expect(term().pasted).toEqual(["pasted"]);
    platform.windows = false;
  });

  it("gives the light theme a palette whose every colour reads on its background, muted text dimmer; the dark keeps xterm's", async () => {
    document.documentElement.dataset.theme = "light";
    await mounted();
    const theme = term().options.theme as Record<string, string>;
    const names = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white", "brightBlack", "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan", "brightWhite"];
    for (const name of names) {
      expect(theme[name], name).toBe(LIGHT_ANSI[name as keyof typeof LIGHT_ANSI]);
      // Bright black is muted text (autosuggestions, secondary lines): it reads, but dimmer than the rest.
      if (name === "brightBlack") {
        expect(contrast(theme[name], "#fffdf8"), name).toBeGreaterThanOrEqual(3);
        expect(contrast(theme[name], "#fffdf8"), name).toBeLessThan(4.5);
      } else expect(contrast(theme[name], "#fffdf8"), name).toBeGreaterThanOrEqual(4.5);
    }
    delete document.documentElement.dataset.theme;
    mountLive(host(), { pid: 42 });
    expect((term().options.theme as Record<string, string>).white).toBeUndefined();
  });

  it("takes Maya's new theme while it is open, and stops following it once disposed", async () => {
    const handle = await mounted();
    const theme = () => term().options.theme as Record<string, string>;
    expect(theme().white).toBeUndefined();
    document.documentElement.dataset.theme = "light";
    await flush();
    expect(theme().white).toBe(LIGHT_ANSI.white);
    expect(theme().brightBlack).toBe(LIGHT_ANSI.brightBlack);
    delete document.documentElement.dataset.theme;
    await flush();
    expect(theme().white).toBeUndefined();
    handle.dispose();
    document.documentElement.dataset.theme = "light";
    await flush();
    expect(theme().white).toBeUndefined();
  });
});

function luminance(hex: string): number {
  const [red, green, blue] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16) / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

/** WCAG contrast ratio of two #rrggbb colours. */
function contrast(first: string, second: string): number {
  const [lighter, darker] = [luminance(first), luminance(second)].sort((a, b) => b - a);
  return (lighter + 0.05) / (darker + 0.05);
}

describe("copyPasteKey", () => {
  const key = (key: string, mods: Partial<KeyboardEventInit> = {}) => new KeyboardEvent("keydown", { key, ...mods });

  it("maps the platform's copy and paste keys", () => {
    expect(copyPasteKey(key("c", { metaKey: true }), "mac")).toBe("copy");
    expect(copyPasteKey(key("v", { metaKey: true }), "mac")).toBe("paste");
    expect(copyPasteKey(key("c", { ctrlKey: true }), "mac")).toBeNull();
    expect(copyPasteKey(key("C", { ctrlKey: true, shiftKey: true }), "linux")).toBe("copy");
    expect(copyPasteKey(key("V", { ctrlKey: true, shiftKey: true }), "linux")).toBe("paste");
    expect(copyPasteKey(key("c", { ctrlKey: true }), "linux")).toBeNull();
    expect(copyPasteKey(key("c", { metaKey: true }), "linux")).toBeNull();
    expect(copyPasteKey(key("x", { metaKey: true }), "mac")).toBeNull();
  });

  it("leaves plain Ctrl+C and Ctrl+V to the program on Linux, even with text selected", () => {
    expect(copyPasteKey(key("c", { ctrlKey: true }), "linux", true)).toBeNull();
    expect(copyPasteKey(key("v", { ctrlKey: true }), "linux")).toBeNull();
  });

  it("copies on Ctrl+C with text selected, and pastes on Ctrl+V, on Windows", () => {
    expect(copyPasteKey(key("c", { ctrlKey: true }), "windows", true)).toBe("copy");
    expect(copyPasteKey(key("c", { ctrlKey: true }), "windows", false)).toBeNull();
    expect(copyPasteKey(key("v", { ctrlKey: true }), "windows")).toBe("paste");
    expect(copyPasteKey(key("C", { ctrlKey: true, shiftKey: true }), "windows")).toBe("copy");
    expect(copyPasteKey(key("V", { ctrlKey: true, shiftKey: true }), "windows")).toBe("paste");
    expect(copyPasteKey(key("r", { ctrlKey: true }), "windows", true)).toBeNull();
  });
});

describe("mountLive on a remote session", () => {
  type Frame = { seq: number; kind: string; [field: string]: unknown };
  const send = (frame: Frame) => (FakeChannel.last as { onmessage: (m: Frame) => void }).onmessage(frame);
  const b64 = (s: string) => btoa(s);
  const snapshot = (text: string, rows = 40, cols = 120): Frame => ({ seq: 0, kind: "attached", snapshot: b64(text), rows, cols });
  /** What was drawn since the terminal was last reset. */
  const drawn = () => {
    const c = term().calls;
    return c.slice(c.lastIndexOf("reset") + 1).filter((x) => x.startsWith("write ")).map((x) => x.slice(6));
  };
  const resizes = () => invoke.mock.calls.filter((c) => /resize/.test(String(c[0])));

  /** Mounts a remote viewer whose attach resolves to `sub`, with its snapshot drawn. */
  async function remote(sub = 5) {
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(sub) : Promise.resolve(null)));
    const handle = mountLive(host(), { session: "s1", remote: true });
    await flush();
    send(snapshot("hi"));
    return handle;
  }

  beforeEach(() => {
    document.body.innerHTML = "";
    invoke.mockReset();
    FakeFit.proposed = { rows: 40, cols: 120 };
    FakeTerminal.last = null;
    FakeChannel.last = null;
    observed = null;
    vi.useRealTimers();
  });

  it("attaches by session id through live_attach_remote and draws the snapshot at the host's size", async () => {
    await remote();
    expect(calls("live_attach_remote")).toEqual([["live_attach_remote", { sessionId: "s1", onFrame: FakeChannel.last }]]);
    expect(calls("native_attach")).toEqual([]);
    const c = term().calls;
    expect(c.indexOf("resize 40x120")).toBeLessThan(c.indexOf("reset"));
    expect(drawn()).toEqual(["hi"]);
    send({ seq: 1, kind: "output", data: b64("x") });
    expect(drawn()).toEqual(["hi", "x"]);
  });

  it("frames_that_arrive_before_the_snapshot_are_drawn_after_it", async () => {
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    mountLive(host(), { session: "s1", remote: true });
    await flush();
    send({ seq: 2, kind: "output", data: b64("c") });
    send({ seq: 1, kind: "output", data: b64("b") });
    expect(term().text).toEqual([]);
    send(snapshot("a"));
    send({ seq: 3, kind: "output", data: b64("d") });
    expect(term().calls).toContain("resize 40x120");
    expect(drawn()).toEqual(["a", "b", "c", "d"]);
    expect(calls("live_detach_remote")).toEqual([]);
    expect(calls("live_attach_remote")).toHaveLength(1);
  });

  it("a_remote_viewer_never_resizes", async () => {
    await remote();
    FakeFit.proposed = { rows: 30, cols: 100 };
    observed!();
    await flush();
    send({ seq: 1, kind: "size", rows: 20, cols: 90 });
    observed!();
    await flush();
    expect(resizes()).toEqual([]);
    expect(term().calls).not.toContain("resize 30x100");
  });

  it("a size frame resizes the remote terminal", async () => {
    await remote();
    send({ seq: 1, kind: "size", rows: 30, cols: 100 });
    expect(term().calls[term().calls.length - 1]).toBe("resize 30x100");
    expect(resizes()).toEqual([]);
  });

  it("fits the font to the host's columns, on the snapshot, on a size frame and when the panel resizes", async () => {
    const h = host();
    let width = 1200;
    Object.defineProperty(h, "clientWidth", { get: () => width });
    Object.defineProperty(h, "clientHeight", { get: () => 10_000 });
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    mountLive(h, { session: "s1", remote: true });
    await flush();
    send(snapshot("hi"));
    expect(term().options.fontSize).toBe(12.5);
    send({ seq: 1, kind: "size", rows: 40, cols: 200 });
    expect(term().options.fontSize).toBe(fitFont(1200, 200));
    width = 600;
    observed!();
    expect(term().options.fontSize).toBe(8);
  });

  it("fits the font to the host's lines too, the smaller fit winning", async () => {
    const h = host();
    let height = 1000;
    Object.defineProperty(h, "clientWidth", { get: () => 1200 });
    Object.defineProperty(h, "clientHeight", { get: () => height });
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    mountLive(h, { session: "s1", remote: true });
    await flush();
    send(snapshot("hi", 40, 120));
    expect(term().options.fontSize).toBe(12.5);
    height = 480;
    observed!();
    expect(term().options.fontSize).toBe(fitFontHeight(480, 40));
    expect(term().options.fontSize).toBe(10);
  });

  it("keeps the cursor's line in view when the screen is taller than the panel", async () => {
    const h = host();
    let scrollTop = 0;
    Object.defineProperty(h, "clientHeight", { get: () => 200 });
    Object.defineProperty(h, "scrollHeight", { get: () => 600 });
    Object.defineProperty(h, "scrollTop", { get: () => scrollTop, set: (v: number) => (scrollTop = v) });
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    mountLive(h, { session: "s1", remote: true });
    // jsdom lays nothing out: the screen is 50 lines of 10 px, 8 px below the panel's top.
    const xterm = document.createElement("div");
    const screen = document.createElement("div");
    screen.className = "xterm-screen";
    xterm.append(screen);
    h.append(xterm);
    Object.defineProperty(screen, "offsetHeight", { get: () => 500 });
    screen.getBoundingClientRect = () => ({ top: 8 - scrollTop }) as DOMRect;
    h.getBoundingClientRect = () => ({ top: 0 }) as DOMRect;
    term().element = xterm;
    await flush();
    send(snapshot("hi", 50, 80));
    term().buffer.active.cursorY = 45;
    // Only once xterm has parsed the write is the cursor where it says.
    expect(scrollTop).toBe(0);
    term().parse();
    // Line 45 runs from 458 to 468 px: the panel's 200 px end with it.
    expect(scrollTop).toBe(268);
    term().buffer.active.cursorY = 2;
    send({ seq: 1, kind: "output", data: b64("\x1b[H") });
    term().parse();
    expect(scrollTop).toBe(28);
  });

  it("types keys into the remote terminal by its sub, and the extra keys follow the cursor mode", async () => {
    const handle = await remote(5);
    term().dataListener!("é");
    handle.press("ctrl-c");
    handle.press("up");
    term().modes.applicationCursorKeysMode = true;
    handle.press("up");
    expect(calls("live_input_remote").map((c) => c[1])).toEqual([
      { sub: 5, data: "w6k=" },
      { sub: 5, data: b64("\x03") },
      { sub: 5, data: b64("\x1b[A") },
      { sub: 5, data: b64("\x1bOA") },
    ]);
    expect(calls("native_input")).toEqual([]);
  });

  it("a local viewer's extra keys go to native_input", async () => {
    const handle = await mounted();
    handle.press("esc");
    expect(calls("native_input")).toEqual([["native_input", { term: 7, data: b64("\x1b") }]]);
  });

  it("detaches its sub on dispose, and at once when disposed before the attach resolves", async () => {
    const handle = await remote(5);
    handle.dispose();
    expect(calls("live_detach_remote")).toEqual([["live_detach_remote", { sub: 5 }]]);
    expect(term().disposed).toBe(true);

    invoke.mockReset();
    let resolve: (sub: number) => void = () => {};
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? new Promise((r) => (resolve = r)) : Promise.resolve(null)));
    const early = mountLive(host(), { session: "s1", remote: true });
    early.dispose();
    resolve(6);
    await flush();
    expect(calls("live_detach_remote")).toEqual([["live_detach_remote", { sub: 6 }]]);
  });

  it("shows that the session ended and stops typing", async () => {
    await remote();
    send({ seq: 1, kind: "exit" });
    expect(term().text.join("")).toContain("[Session ended]");
    term().dataListener!("x");
    expect(calls("live_input_remote")).toEqual([]);
  });

  it("tells onEnd once when the remote session exits, but not on an error", async () => {
    const onEnd = vi.fn();
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    mountLive(host(), { session: "s1", remote: true }, { format: false, onEnd });
    await flush();
    send(snapshot("hi"));
    send({ seq: 1, kind: "exit" });
    send({ seq: 2, kind: "exit" });
    expect(onEnd).toHaveBeenCalledTimes(1);

    const failed = vi.fn();
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(6) : Promise.resolve(null)));
    mountLive(host(), { session: "s2", remote: true }, { format: false, onEnd: failed });
    await flush();
    send({ seq: 0, kind: "error", message: "No such session." });
    expect(failed).not.toHaveBeenCalled();
  });

  it("shows an error frame and does not attach again", async () => {
    vi.useFakeTimers();
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    const handle = mountLive(host(), { session: "s1", remote: true });
    await vi.advanceTimersByTimeAsync(0);
    send({ seq: 0, kind: "error", message: "That Maya cannot share a live terminal. Update it." });
    expect(term().text.join("")).toContain("[That Maya cannot share a live terminal. Update it.]");
    await vi.advanceTimersByTimeAsync(REATTACH_MS * 3);
    expect(calls("live_attach_remote")).toHaveLength(1);
    term().dataListener!("x");
    handle.dispose();
    // The error ended the sub: nothing is typed into it or detached from it.
    expect(calls("live_input_remote")).toEqual([]);
    expect(calls("live_detach_remote")).toEqual([]);
  });

  it("shows why the first attach was refused and does not try again", async () => {
    vi.useFakeTimers();
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.reject("That Maya is not connected.") : Promise.resolve(null)));
    mountLive(host(), { session: "s1", remote: true });
    await vi.advanceTimersByTimeAsync(0);
    expect(term().text.join("")).toContain("[That Maya is not connected.]");
    await vi.advanceTimersByTimeAsync(REATTACH_MS * 3);
    expect(calls("live_attach_remote")).toHaveLength(1);
  });

  it("a_lost_viewer_attaches_again", async () => {
    vi.useFakeTimers();
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    const handle = mountLive(host(), { session: "s1", remote: true });
    await vi.advanceTimersByTimeAsync(0);
    send(snapshot("hi"));
    send({ seq: 0, kind: "lost" });
    expect(term().text[term().text.length - 1]).toContain("[Connection lost. Reconnecting…]");
    // The lost sub is gone: nothing is typed into it or detached from it.
    term().dataListener!("x");
    expect(calls("live_input_remote")).toEqual([]);
    await vi.advanceTimersByTimeAsync(REATTACH_MS - 1);
    expect(calls("live_attach_remote")).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(calls("live_attach_remote")).toHaveLength(2);
    // Each try has its own channel: the old one is no longer heard.
    expect(calls("live_attach_remote")[1][1].onFrame).not.toBe(calls("live_attach_remote")[0][1].onFrame);
    expect(calls("live_detach_remote")).toEqual([]);
    send(snapshot("back"));
    expect(drawn()).toEqual(["back"]);
    await vi.advanceTimersByTimeAsync(REATTACH_MS * 3);
    expect(calls("live_attach_remote")).toHaveLength(2);
    term().dataListener!("y");
    expect(calls("live_input_remote")).toEqual([["live_input_remote", { sub: 5, data: b64("y") }]]);
    handle.dispose();
  });

  it("a lost that comes before the attach resolves still attaches again, never touching the lost sub", async () => {
    vi.useFakeTimers();
    let resolve: (sub: number) => void = () => {};
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? new Promise((r) => (resolve = r)) : Promise.resolve(null)));
    const handle = mountLive(host(), { session: "s1", remote: true });
    send({ seq: 0, kind: "lost" });
    resolve(5);
    await vi.advanceTimersByTimeAsync(0);
    term().dataListener!("x");
    expect(calls("live_input_remote")).toEqual([]);
    await vi.advanceTimersByTimeAsync(REATTACH_MS);
    expect(calls("live_attach_remote")).toHaveLength(2);
    resolve(6);
    await vi.advanceTimersByTimeAsync(0);
    handle.dispose();
    expect(calls("live_detach_remote")).toEqual([["live_detach_remote", { sub: 6 }]]);
  });

  it("a refused try after a lost keeps trying, quietly, until the snapshot comes", async () => {
    vi.useFakeTimers();
    let up = false;
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? (up ? Promise.resolve(7) : Promise.reject("That Maya is not connected.")) : Promise.resolve(null)));
    up = true;
    mountLive(host(), { session: "s1", remote: true });
    await vi.advanceTimersByTimeAsync(0);
    send(snapshot("hi"));
    up = false;
    send({ seq: 1, kind: "output", data: b64("x") });
    send({ seq: 0, kind: "lost" });
    await vi.advanceTimersByTimeAsync(REATTACH_MS * 2);
    expect(calls("live_attach_remote")).toHaveLength(3);
    expect(term().text.join("")).not.toContain("not connected");
    expect(term().text.filter((t) => t.includes("Reconnecting"))).toHaveLength(1);
    up = true;
    await vi.advanceTimersByTimeAsync(REATTACH_MS);
    expect(calls("live_attach_remote")).toHaveLength(4);
    send(snapshot("back"));
    await vi.advanceTimersByTimeAsync(REATTACH_MS * 3);
    expect(calls("live_attach_remote")).toHaveLength(4);
    expect(drawn()).toEqual(["back"]);
  });

  it("disposed while it waits to try again, it never tries", async () => {
    vi.useFakeTimers();
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(5) : Promise.resolve(null)));
    const handle = mountLive(host(), { session: "s1", remote: true });
    await vi.advanceTimersByTimeAsync(0);
    send({ seq: 0, kind: "lost" });
    expect(vi.getTimerCount()).toBe(1);
    handle.dispose();
    expect(vi.getTimerCount()).toBe(0);
    await vi.advanceTimersByTimeAsync(REATTACH_MS * 3);
    expect(calls("live_attach_remote")).toHaveLength(1);
    expect(calls("live_detach_remote")).toEqual([]);
  });

  it("a gap in the numbering attaches again", async () => {
    let next = 5;
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(next++) : Promise.resolve(null)));
    mountLive(host(), { session: "s1", remote: true });
    await flush();
    send(snapshot("hi"));
    send({ seq: 1, kind: "output", data: b64("a") });
    const first = FakeChannel.last;
    send({ seq: 3, kind: "output", data: b64("c") });
    expect(drawn()).toEqual(["hi", "a"]);
    expect(calls("live_detach_remote")).toEqual([["live_detach_remote", { sub: 5 }]]);
    expect(calls("live_attach_remote")).toHaveLength(2);
    expect(term().text.join("")).not.toContain("Reconnecting");
    await flush();
    // The old channel is no longer heard; the new one draws afresh.
    (first as { onmessage: (m: Frame) => void }).onmessage({ seq: 4, kind: "output", data: b64("old") });
    send(snapshot("fresh"));
    send({ seq: 1, kind: "output", data: b64("b") });
    expect(drawn()).toEqual(["fresh", "b"]);
    term().dataListener!("k");
    expect(calls("live_input_remote")).toEqual([["live_input_remote", { sub: 6, data: b64("k") }]]);
  });
});

describe("covers on a remote session", () => {
  type Frame = { seq: number; kind: string; [field: string]: unknown };
  const send = (frame: Frame) => (FakeChannel.last as { onmessage: (m: Frame) => void }).onmessage(frame);

  beforeEach(() => {
    document.body.innerHTML = "";
    invoke.mockReset();
    FakeTerminal.last = null;
    FakeChannel.last = null;
  });

  it("a_remote_reattach_keeps_swap", async () => {
    let next = 5;
    invoke.mockImplementation((cmd: string) => (cmd === "live_attach_remote" ? Promise.resolve(next++) : Promise.resolve(null)));
    const handle = mountLive(host(), { session: "s1", remote: true }, { sessionId: "s1", format: true });
    await flush();
    send({ seq: 0, kind: "attached", snapshot: btoa("hi"), rows: 40, cols: 120 });
    handle.addReplies([{ id: "u1:0", text: "**one**", cwd: "/p", agent: "claude" }]);
    // A gap in the numbering: the link attaches again and draws a fresh snapshot.
    send({ seq: 2, kind: "output", data: btoa("x") });
    expect(calls("live_attach_remote")).toHaveLength(2);
    await flush();
    send({ seq: 0, kind: "attached", snapshot: btoa("fresh"), rows: 40, cols: 120 });
    expect(term().calls.filter((c) => c === "reset")).toHaveLength(2);
    // The same swap goes on: its replies stay, to cover the redrawn rows.
    expect(swap.attach).toHaveBeenCalledTimes(1);
    expect(swap.handle!.clear).not.toHaveBeenCalled();
    expect(swap.handle!.dispose).not.toHaveBeenCalled();
    handle.addReplies([{ id: "u2:0", text: "two", cwd: "/p", agent: "claude" }]);
    expect(swap.handle!.addReply.mock.calls.map((c) => c[0].id)).toEqual(["u1:0", "u2:0"]);
    handle.dispose();
  });
});

describe("covers", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    invoke.mockReset();
    invoke.mockImplementation((cmd: string) => (cmd === "native_attach" ? Promise.resolve(attached) : Promise.resolve(null)));
    FakeTerminal.last = null;
    platform.mac = false;
  });
  const reply = (id: string, text: string) => ({ id, text, cwd: "/p", agent: "claude" as const });
  const keydown = (key: string, mods: Partial<KeyboardEventInit>) => new KeyboardEvent("keydown", { key, cancelable: true, ...mods });
  const pressKey = (key: string, mods: Partial<KeyboardEventInit>) => {
    const ev = keydown(key, mods);
    return { kept: term().keyHandler!(ev), prevented: ev.defaultPrevented };
  };
  const clipboard = () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { value: { writeText, readText: vi.fn(() => Promise.resolve("")) }, configurable: true });
    return writeText;
  };
  /** The options the terminal gave swap. */
  const swapOpts = () => swap.attach.mock.calls[0][1] as { imageUrl(src: string, r: unknown): unknown; onLog?(line: string): void; appKey?(ev: KeyboardEvent): boolean };

  it("formats_only_when_asked", async () => {
    const handle = mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    expect(handle.formats).toBe(true);
    expect(swap.attach).toHaveBeenCalledTimes(1);
    expect(swap.attach.mock.calls[0][0]).toBe(term());
    // Swap needs the terminal's element: it attaches after open.
    expect(term().calls.indexOf("swap attach")).toBeGreaterThan(term().calls.indexOf("open modal__live"));
    handle.dispose();

    swap.attach.mockClear();
    const plain = mountLive(host(), { pid: 1 }, { sessionId: "s", format: false });
    expect(plain.formats).toBe(false);
    plain.addReplies([reply("u1:0", "hi")]);
    plain.toggleRaw();
    // No options at all: the cardless terminal of a session just started.
    const bare = mountLive(host(), { term: 9 });
    expect(bare.formats).toBe(false);
    expect(swap.attach).not.toHaveBeenCalled();
  });

  it("addReplies_passes_each_reply_with_agent_claude", () => {
    const handle = mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    handle.addReplies([
      { id: "u1:0", text: "one", cwd: "/p" } as never,
      reply("u1:2", "two"),
    ]);
    expect(swap.handle!.addReply.mock.calls.map((c) => c[0])).toEqual([reply("u1:0", "one"), reply("u1:2", "two")]);
  });

  it("loads a cover's pictures through the session's images, and none without a session", () => {
    mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    void swapOpts().imageUrl("shot.png", reply("u1:0", "![x](shot.png)"));
    expect(sessionImageUrl).toHaveBeenCalledWith("s", "shot.png");
    swap.attach.mockClear();
    sessionImageUrl.mockClear();
    mountLive(host(), { pid: 1 }, { format: true });
    expect(swapOpts().imageUrl("shot.png", reply("u1:0", ""))).toBeNull();
    expect(sessionImageUrl).not.toHaveBeenCalled();
  });

  /** A link inside a cover, as swap renders it. */
  const coverLink = (h: HTMLElement, href = "https://example.com/a") => {
    const layer = document.createElement("div");
    layer.className = "swap-layer";
    const a = document.createElement("a");
    a.setAttribute("href", href);
    a.target = "_blank";
    const inner = document.createElement("b");
    a.append(inner);
    layer.append(a);
    h.append(layer);
    return { a, inner };
  };

  it("opens a link in a cover through Maya, and stops the webview following it", () => {
    const h = host();
    mountLive(h, { pid: 1 }, { sessionId: "s", format: true });
    const { inner } = coverLink(h);
    invoke.mockClear();
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    inner.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(calls("open_url")).toEqual([["open_url", { url: "https://example.com/a" }]]);
  });

  it("leaves a link click to whoever already handled it", () => {
    const h = host();
    mountLive(h, { pid: 1 }, { sessionId: "s", format: true });
    const { a } = coverLink(h);
    a.addEventListener("click", (e) => e.preventDefault());
    invoke.mockClear();
    a.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    expect(calls("open_url")).toEqual([]);
  });

  it("leaves a linked picture to swap's pop-over, and still opens the link's text", () => {
    const h = host();
    mountLive(h, { pid: 1 }, { sessionId: "s", format: true });
    const { a, inner } = coverLink(h);
    const body = document.createElement("div");
    body.className = "swap-body";
    const img = document.createElement("img");
    a.parentElement!.append(body);
    body.append(a);
    a.append(img);
    invoke.mockClear();
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    img.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(false);
    expect(calls("open_url")).toEqual([]);
    inner.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    expect(calls("open_url")).toEqual([["open_url", { url: "https://example.com/a" }]]);
  });

  it("opens no cover link when the terminal does not format, or after dispose", () => {
    const h = host();
    mountLive(h, { pid: 1 }, { format: false });
    const { a } = coverLink(h);
    invoke.mockClear();
    a.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    expect(calls("open_url")).toEqual([]);
    const h2 = host();
    const handle = mountLive(h2, { pid: 1 }, { sessionId: "s", format: true });
    const l2 = coverLink(h2);
    handle.dispose();
    l2.a.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    expect(calls("open_url")).toEqual([]);
  });

  it("writes swap's log lines to Maya's log", () => {
    mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    invoke.mockClear();
    swapOpts().onLog!("covered u1:0");
    expect(calls("log_line")).toEqual([["log_line", { text: "covered u1:0" }]]);
  });

  it("raw_shortcut_toggles", async () => {
    for (const mac of [true, false]) {
      platform.mac = mac;
      swap.attach.mockClear();
      mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
      await flush();
      const mods = mac ? { metaKey: true, shiftKey: true } : { ctrlKey: true, shiftKey: true };
      expect(pressKey("R", mods)).toEqual({ kept: false, prevented: true });
      expect(swap.handle!.setRaw.mock.calls).toEqual([[true]]);
      // The key's keyup is Maya's too, and toggles nothing.
      expect(term().keyHandler!(new KeyboardEvent("keyup", { key: "R", ...mods }))).toBe(false);
      expect(pressKey("R", mods)).toEqual({ kept: false, prevented: true });
      expect(swap.handle!.setRaw.mock.calls).toEqual([[true], [false]]);
      expect(calls("native_input")).toEqual([]);
    }
  });

  it("leaves the raw shortcut to the program when the terminal does not format", async () => {
    mountLive(host(), { pid: 1 }, { format: false });
    await flush();
    expect(pressKey("R", { ctrlKey: true, shiftKey: true })).toEqual({ kept: true, prevented: false });
  });

  it("press_raw_toggles_and_sends_nothing", async () => {
    const handle = mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    await flush();
    handle.press("raw");
    handle.press("raw");
    expect(swap.handle!.setRaw.mock.calls).toEqual([[true], [false]]);
    expect(calls("native_input")).toEqual([]);
    handle.toggleRaw();
    expect(swap.handle!.setRaw.mock.calls).toEqual([[true], [false], [true]]);
    // A terminal that does not format sends nothing for it either.
    mountLive(host(), { pid: 1 }, { format: false });
    await flush();
    invoke.mockClear();
    const plain = mountLive(host(), { pid: 1 });
    await flush();
    plain.press("raw");
    expect(calls("native_input")).toEqual([]);
  });

  it("copy_takes_the_cover_selection_first", async () => {
    const writeText = clipboard();
    const h = host();
    mountLive(h, { pid: 1 }, { sessionId: "s", format: true });
    await flush();
    term().selection = "terminal text";
    swap.coverSelection.mockReturnValue("x");
    expect(pressKey("C", { ctrlKey: true, shiftKey: true })).toEqual({ kept: false, prevented: true });
    expect(swap.coverSelection).toHaveBeenCalledWith(h);
    expect(writeText).toHaveBeenLastCalledWith("x");
    swap.coverSelection.mockReturnValue("");
    pressKey("C", { ctrlKey: true, shiftKey: true });
    expect(writeText).toHaveBeenLastCalledWith("terminal text");
  });

  it("swap's appKey runs Maya's raw and copy keys while text is selected in a cover", async () => {
    const writeText = clipboard();
    mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    await flush();
    const appKey = swapOpts().appKey!;
    swap.coverSelection.mockReturnValue("picked");
    const copy = keydown("C", { ctrlKey: true, shiftKey: true });
    expect(appKey(copy)).toBe(true);
    expect(copy.defaultPrevented).toBe(true);
    expect(writeText).toHaveBeenCalledWith("picked");
    expect(appKey(keydown("R", { ctrlKey: true, shiftKey: true }))).toBe(true);
    expect(swap.handle!.setRaw).toHaveBeenCalledWith(true);
    // Any other key is not Maya's: swap gives it to the terminal.
    expect(appKey(keydown("a", {}))).toBe(false);
    expect(appKey(keydown("c", { ctrlKey: true }))).toBe(false);
  });

  it("a new terminal selection drops the one in a cover, so copy takes the newer", async () => {
    mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    await flush();
    const p = document.createElement("p");
    p.textContent = "cover text";
    document.body.append(p);
    window.getSelection()!.selectAllChildren(p);
    swap.coverSelection.mockReturnValue("cover text");
    term().selection = "terminal";
    term().selectionListener!();
    expect(window.getSelection()!.isCollapsed).toBe(true);
  });

  it("a click on a cover gives the terminal back its focus, unless it selected text", async () => {
    const h = host();
    const handle = mountLive(h, { pid: 1 }, { sessionId: "s", format: true });
    await flush();
    const layer = document.createElement("div");
    layer.className = "swap-layer";
    const button = document.createElement("button");
    layer.append(button);
    h.append(layer);
    const focuses = () => term().calls.filter((c) => c === "focus").length;
    button.click();
    expect(focuses()).toBe(1);
    // A click elsewhere in the terminal is xterm's own.
    h.click();
    expect(focuses()).toBe(1);
    const p = document.createElement("p");
    p.textContent = "chosen";
    layer.append(p);
    window.getSelection()!.selectAllChildren(p);
    button.click();
    expect(focuses()).toBe(1);
    window.getSelection()!.removeAllRanges();
    handle.dispose();
    button.click();
    expect(focuses()).toBe(1);
  });

  it("dispose_disposes_swap", async () => {
    const handle = mountLive(host(), { pid: 1 }, { sessionId: "s", format: true });
    await flush();
    handle.dispose();
    expect(swap.handle!.dispose).toHaveBeenCalledTimes(1);
    expect(term().disposed).toBe(true);
    handle.dispose();
    expect(swap.handle!.dispose).toHaveBeenCalledTimes(1);
    handle.addReplies([reply("u1:0", "late")]);
    expect(swap.handle!.addReply).not.toHaveBeenCalled();
  });
});

describe("rawKey", () => {
  const key = (key: string, mods: Partial<KeyboardEventInit> = {}) => new KeyboardEvent("keydown", { key, ...mods });

  it("is Cmd+Shift+R on macOS and Ctrl+Shift+R elsewhere", () => {
    expect(rawKey(key("R", { metaKey: true, shiftKey: true }), true)).toBe(true);
    expect(rawKey(key("r", { metaKey: true, shiftKey: true }), true)).toBe(true);
    expect(rawKey(key("R", { ctrlKey: true, shiftKey: true }), false)).toBe(true);
    expect(rawKey(key("R", { ctrlKey: true, shiftKey: true }), true)).toBe(false);
    expect(rawKey(key("R", { metaKey: true, shiftKey: true }), false)).toBe(false);
    expect(rawKey(key("r", { ctrlKey: true }), false)).toBe(false);
    expect(rawKey(key("r", { ctrlKey: true }), true)).toBe(false);
    expect(rawKey(key("r", { metaKey: true }), true)).toBe(false);
    expect(rawKey(key("C", { metaKey: true, shiftKey: true }), true)).toBe(false);
    expect(rawKey(key("R", { ctrlKey: true, shiftKey: true, altKey: true }), false)).toBe(false);
  });
});

describe("the extra keys", () => {
  it("keyBytes follows the cursor mode", () => {
    expect(keyBytes("up", false)).toBe("\x1b[A");
    expect(keyBytes("up", true)).toBe("\x1bOA");
    expect(keyBytes("down", false)).toBe("\x1b[B");
    expect(keyBytes("right", true)).toBe("\x1bOC");
    expect(keyBytes("left", false)).toBe("\x1b[D");
    expect(keyBytes("esc", true)).toBe("\x1b");
    expect(keyBytes("tab", false)).toBe("\t");
    expect(keyBytes("ctrl-c", true)).toBe("\x03");
    expect(EXTRA_KEYS.map(([, l]) => l)).toEqual(["Esc", "Tab", "Ctrl+C", "←", "↑", "↓", "→", "Raw"]);
    expect(EXTRA_KEYS.map(([k]) => k)).toEqual(["esc", "tab", "ctrl-c", "left", "up", "down", "right", "raw"]);
    expect(EXTRA_KEYS[EXTRA_KEYS.length - 1]).toEqual(["raw", "Raw"]);
  });

  it("fitFontHeight fits the lines between 8 and 12.5", () => {
    expect(fitFontHeight(300, 50)).toBe(8);
    expect(fitFontHeight(600, 24)).toBe(12.5);
    expect(fitFontHeight(400, 40)).toBe(8);
    expect(fitFontHeight(480, 40)).toBe(10);
  });

  it("fitFont fits the columns between 8 and 12.5", () => {
    expect(fitFont(1200, 120)).toBe(12.5);
    expect(fitFont(400, 120)).toBe(8);
    expect(fitFont(800, 120)).toBe(11);
  });
});
