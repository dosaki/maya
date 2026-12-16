import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetPendingForTests } from "./pending";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

import { setLocalMachine } from "./machines";
import { CLAUDE_AGENT, closeNewSession, openNewSession, type SendTo } from "./newsession";
import { setNativeOpener } from "./nativeopen";
import type { Card } from "./types";

const flush = () => new Promise((r) => setTimeout(r, 0));
/** The Directory choice on screen, by its label. */
const chosenDir = () => {
  const s = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
  return s.options[s.selectedIndex]?.textContent;
};

describe("new-session options", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
  });
  afterEach(() => closeNewSession());

  it("sends the chosen options and remembers them for the next open", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return Promise.resolve({ dir: "/x/dev/a", how: "chosen" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    document.querySelector<HTMLSelectElement>("select[name=model]")!.value = "opus";
    document.querySelector<HTMLSelectElement>("select[name=mode]")!.value = "plan";
    // Options survive a close before any start, like the prompt draft.
    closeNewSession();
    await openNewSession();
    await flush();
    expect(document.querySelector<HTMLSelectElement>("select[name=model]")!.value).toBe("opus");
    document.querySelector<HTMLSelectElement>("select[name=dir]")!.value = "a";
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(invoke).toHaveBeenCalledWith("start_session", { dir: "a", prompt: "fix ci", options: { agent: "claude-code", name: "", model: "opus", effort: "", mode: "plan", worktree: false }, machine: "" });
    await flush();
    await flush();
    closeNewSession();
    await openNewSession();
    await flush();
    expect(document.querySelector<HTMLSelectElement>("select[name=model]")!.value).toBe("opus");
    expect(document.querySelector<HTMLSelectElement>("select[name=mode]")!.value).toBe("plan");
    // Remembered options are module state: put them back to Default for the other tests.
    for (const sel of document.querySelectorAll<HTMLSelectElement>("select")) sel.value = "";
  });

  it("opens a Native session's terminal at once, in place of the form", async () => {
    const opened: [number, string][] = [];
    setNativeOpener((term, dir) => {
      closeNewSession();
      opened.push([term, dir]);
    });
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return Promise.resolve({ dir: "/x/dev/a", how: "chosen", nativeTerm: 4 });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    document.querySelector<HTMLSelectElement>("select[name=dir]")!.value = "a";
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    await flush();
    await flush();
    setNativeOpener(null);
    expect(opened).toEqual([[4, "/x/dev/a"]]);
    expect(document.getElementById("toast")!.textContent).toBe("Started in a");
    // The start spent the prompt: the next form opens empty, so it cannot start the session twice.
    await openNewSession();
    await flush();
    expect(document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!.value).toBe("");
    closeNewSession();
  });

  it("enables Start only once the agent listing has landed, so a prompt cannot start under the wrong agent", async () => {
    let settle: (v: { agents: unknown[]; names: boolean }) => void = () => {};
    const listing = new Promise<{ agents: unknown[]; names: boolean }>((r) => { settle = r; });
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return listing;
      if (cmd === "get_config") return Promise.resolve({ agent: "claude-code" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix the build";
    ta.dispatchEvent(new Event("input"));
    expect(document.querySelector<HTMLButtonElement>("button[data-action=start]")!.disabled).toBe(true);
    settle({ agents: [CLAUDE_AGENT], names: true });
    await flush();
    await flush();
    expect(document.querySelector<HTMLButtonElement>("button[data-action=start]")!.disabled).toBe(false);
    closeNewSession();
  });

  it("defaults to Maya's agent, and remembers each agent's options", async () => {
    const codex = { harness: "codex", models: [{ id: "gpt-5.5", label: "GPT-5.5", efforts: ["low"] }], efforts: ["low"], modes: ["read-only"] };
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT, codex], names: true });
      if (cmd === "get_config") return Promise.resolve({ agent: "codex" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    // Maya's own agent (codex, from the config) is offered without choosing it.
    expect(document.querySelector<HTMLSelectElement>("select[name=agent]")!.value).toBe("codex");
    document.querySelector<HTMLSelectElement>("select[name=model]")!.value = "gpt-5.5";
    closeNewSession();
    await openNewSession();
    await flush();
    expect(document.querySelector<HTMLSelectElement>("select[name=agent]")!.value).toBe("codex");
    expect(document.querySelector<HTMLSelectElement>("select[name=model]")!.value).toBe("gpt-5.5");
    // Back to Claude Code with Default options for the other tests.
    const back = document.querySelector<HTMLSelectElement>("select[name=agent]")!;
    back.value = "claude-code";
    back.dispatchEvent(new Event("change"));
    for (const sel of document.querySelectorAll<HTMLSelectElement>("select[name=model], select[name=effort], select[name=mode]")) sel.value = "";
  });

  it("a list_agents failure leaves Claude Code alone", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      return Promise.reject(new Error("no"));
    });
    await openNewSession();
    await flush();
    expect(document.querySelector("select[name=agent]")).toBeNull();
    expect(document.querySelector("select[name=model]")).not.toBeNull();
    // This Mac's Maya takes names whatever the listing did.
    expect(document.querySelector("input[name=name]")).not.toBeNull();
  });

  it("keeps the focus and the typed name when the agents arrive", async () => {
    let resolveAgents: (v: unknown) => void = () => {};
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return new Promise((r) => { resolveAgents = r; });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const name = document.querySelector<HTMLInputElement>("input[name=name]")!;
    name.focus();
    name.value = "Fix CI";
    name.dispatchEvent(new Event("input"));
    resolveAgents({ agents: [CLAUDE_AGENT], names: true });
    await flush();
    const after = document.querySelector<HTMLInputElement>("input[name=name]")!;
    const focused = document.activeElement;
    const typed = after.value;
    // The name is a draft like the prompt: clear it for the other tests, even if this one fails.
    after.value = "";
    expect(after).not.toBe(name);
    expect(focused).toBe(after);
    expect(typed).toBe("Fix CI");
    // Changing the model repaints too, and the Model select keeps the focus.
    const model = document.querySelector<HTMLSelectElement>("select[name=model]")!;
    model.focus();
    model.value = "opus";
    model.dispatchEvent(new Event("change"));
    const modelAfter = document.querySelector<HTMLSelectElement>("select[name=model]")!;
    const focusedAfter = document.activeElement;
    modelAfter.value = "";
    expect(modelAfter).not.toBe(model);
    expect(focusedAfter).toBe(modelAfter);
  });
});

describe("new-session flow", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });
  afterEach(() => {
    closeNewSession();
    vi.useRealTimers();
  });

  it("says a session with no clear folder starts in the projects directory, naming no agent", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return Promise.resolve({ dir: "/x/dev", how: "fallback" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    await flush();
    await flush();
    expect(document.querySelector(".modal__status")?.textContent).toBe("Started in dev (no clear match, so the projects directory itself)");
  });

  it("clears the prompt after a successful start, keeps Start disabled, ignores a second click and closes", async () => {
    let resolveStart: (v: unknown) => void = () => {};
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return new Promise((r) => { resolveStart = r; });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(invoke).toHaveBeenCalledWith("start_session", { dir: null, prompt: "fix ci", options: { agent: "claude-code", name: "", model: "", effort: "", mode: "", worktree: false }, machine: "" });
    resolveStart({ dir: "/x/dev/a", how: "classifier" });
    await flush();
    await flush();
    const after = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    expect(after.value).toBe("");
    expect(document.querySelector<HTMLButtonElement>("button[data-action=start]")!.disabled).toBe(true);
    expect(document.querySelector(".modal__status")?.textContent).toContain("Started in a");
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(invoke.mock.calls.filter((c) => c[0] === "start_session").length).toBe(1);
    await vi.advanceTimersByTimeAsync(1600);
    expect(document.querySelector(".modal")).toBeNull();
    await openNewSession();
    await flush();
    expect(document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!.value).toBe("");
  });

  it("keeps the draft and reports the outcome when the modal is closed mid-start", async () => {
    let rejectStart: (e: unknown) => void = () => {};
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return new Promise((_, rej) => { rejectStart = rej; });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "deploy it";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    closeNewSession();
    rejectStart("boom");
    await flush();
    const toast = document.getElementById("toast")!;
    expect(toast.hidden).toBe(false);
    expect(toast.textContent).toBe("boom");
    await openNewSession();
    await flush();
    expect(document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!.value).toBe("deploy it");
  });
});

describe("new-session machine picker", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
  });
  afterEach(() => closeNewSession());

  it("keeps the Machine picker when this Mac has no projects directory, and lists a chosen assistant's folders", async () => {
    invoke.mockImplementation((cmd: string, args: { machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "list_project_dirs") return args.machine ? Promise.resolve(["remote-proj"]) : Promise.reject("Set a projects directory in Settings first.");
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    expect(document.querySelector(".modal__setup")).not.toBeNull();
    expect(document.querySelector("textarea[name=prompt]")).toBeNull();
    const machineSel = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    expect([...machineSel.options].map((o) => o.textContent)).toEqual(["This Mac", "laptop"]);
    machineSel.value = "laptop";
    machineSel.dispatchEvent(new Event("change"));
    await flush();
    expect(document.querySelector(".modal__setup")).toBeNull();
    expect([...document.querySelectorAll<HTMLOptionElement>("select[name=dir] option")].map((o) => o.textContent)).toEqual(["Let Maya choose", "remote-proj", "Other folder…"]);
    expect(document.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("remote-proj");
    // Back on this Mac, the setup hint returns.
    const again = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    again.value = "";
    again.dispatchEvent(new Event("change"));
    await flush();
    expect(document.querySelector(".modal__setup")?.textContent).toContain("Set a projects directory in Settings first.");
  });

  it("keeps a typed path through repaints and the next open, but not Other folder… across a machine switch", async () => {
    let dirs: (v: unknown) => void = () => {};
    invoke.mockImplementation((cmd: string, args: { machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "list_project_dirs") return args.machine ? Promise.resolve(["remote-proj"]) : new Promise((r) => { dirs = r; });
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return Promise.resolve({ dir: "/srv/app", how: "chosen" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    void openNewSession();
    await flush();
    const select = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    select.selectedIndex = select.options.length - 1;
    select.dispatchEvent(new Event("change"));
    document.querySelector<HTMLInputElement>("input[name=dirPath]")!.value = "/srv/app";
    // The folders land late and repaint the form.
    dirs(["a"]);
    await flush();
    expect(chosenDir()).toBe("Other folder…");
    expect(document.querySelector<HTMLInputElement>("input[name=dirPath]")!.value).toBe("/srv/app");
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "go";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(invoke).toHaveBeenCalledWith("start_session", expect.objectContaining({ dir: "/srv/app", machine: "" }));
    await flush();
    closeNewSession();
    // Next time the folders come first again, with the path kept for Other folder….
    dirs = () => {};
    invoke.mockImplementation((cmd: string, args: { machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "list_project_dirs") return Promise.resolve(args.machine ? ["remote-proj"] : ["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const next = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    expect(chosenDir()).toBe("Let Maya choose");
    next.selectedIndex = next.options.length - 1;
    next.dispatchEvent(new Event("change"));
    expect(document.querySelector<HTMLInputElement>("input[name=dirPath]")!.value).toBe("/srv/app");
    // A path on this Mac means nothing on the laptop: the laptop starts on its first folder.
    const machineSel = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    machineSel.value = "laptop";
    machineSel.dispatchEvent(new Event("change"));
    await flush();
    expect(document.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("remote-proj");
    expect(document.querySelector("input[name=dirPath]")).toBeNull();
    // Leave the remembered path empty for the other tests.
    const last = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    last.selectedIndex = last.options.length - 1;
    last.dispatchEvent(new Event("change"));
    document.querySelector<HTMLInputElement>("input[name=dirPath]")!.value = "";
  });

  it("keeps a typed path when the form is closed without a start", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    const chooseOther = () => {
      const s = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
      s.selectedIndex = s.options.length - 1;
      s.dispatchEvent(new Event("change"));
      return document.querySelector<HTMLInputElement>("input[name=dirPath]")!;
    };
    await openNewSession();
    await flush();
    chooseOther().value = "~/scratch";
    closeNewSession();
    await openNewSession();
    await flush();
    const path = chooseOther();
    expect(path.value).toBe("~/scratch");
    path.value = "";
  });

  it("says to set the projects directory on the assistant when a remote machine lists no folders", async () => {
    invoke.mockImplementation((cmd: string, args: { machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "list_project_dirs") return Promise.resolve(args.machine ? [] : ["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const machineSel = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    machineSel.value = "laptop";
    machineSel.dispatchEvent(new Event("change"));
    await flush();
    const setup = document.querySelector(".modal__setup")!;
    expect(setup.textContent).toContain("Set a projects directory in Settings on laptop");
    expect(setup.querySelector("button[data-action=open-settings]")).toBeNull();
    expect(document.querySelector("select[name=machine]")).not.toBeNull();
  });

  it("without a local machine opens on the first connected assistant and never asks this machine", async () => {
    setLocalMachine(false);
    try {
      invoke.mockImplementation((cmd: string, args?: { machine?: string }) => {
        if (cmd === "list_machines") return Promise.resolve([{ name: "mini", hostname: "mini", platform: "linux", connected: false }, { name: "laptop", hostname: "laptop", platform: "macos", connected: true }]);
        if (cmd === "list_project_dirs") return args?.machine === "laptop" ? Promise.resolve(["hexgrid"]) : Promise.reject(new Error("asked " + args?.machine));
        if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
        if (cmd === "get_config") return Promise.resolve({});
        return Promise.reject(new Error("unexpected " + cmd));
      });
      await openNewSession();
      await flush();
      await flush();
      expect(invoke).not.toHaveBeenCalledWith("list_project_dirs", { machine: "" });
      expect(invoke).toHaveBeenCalledWith("list_project_dirs", { machine: "laptop" });
      expect(document.querySelector<HTMLSelectElement>("select[name=machine]")!.value).toBe("laptop");
      expect([...document.querySelectorAll<HTMLOptionElement>("select[name=dir] option")].map((o) => o.textContent)).toContain("hexgrid");
    } finally {
      setLocalMachine(true);
    }
  });

  it("without any connected assistant asks to pair one", async () => {
    setLocalMachine(false);
    try {
      invoke.mockImplementation((cmd: string) => {
        if (cmd === "list_machines") return Promise.resolve([]);
        if (cmd === "get_config") return Promise.resolve({});
        return Promise.reject(new Error("unexpected " + cmd));
      });
      await openNewSession();
      await flush();
      expect(document.getElementById("modal-host")!.textContent).toContain("Pair an assistant first.");
      expect(invoke).not.toHaveBeenCalledWith("list_project_dirs", expect.anything());
    } finally {
      setLocalMachine(true);
    }
  });
});

describe("new-session terminal pick", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
  });
  afterEach(() => closeNewSession());

  const mac = { platform: "macos", choices: ["terminal", "iterm", "native"], default: "terminal" };
  const linux = { platform: "linux", choices: ["terminal", "native"], default: "native" };
  const machines = [
    { name: "A", hostname: "a", platform: "macos", connected: true },
    { name: "B", hostname: "b", platform: "linux", connected: true },
  ];

  it("shows the last-chosen machine's choices when the earlier machine's listing lands late", async () => {
    const pending: Record<string, (v: unknown) => void> = {};
    invoke.mockImplementation((cmd: string, args?: { machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve(machines);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") {
        if (args?.machine === "") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
        return new Promise((r) => { pending[args!.machine!] = r; });
      }
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const choose = async (m: string) => {
      const sel = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
      sel.value = m;
      sel.dispatchEvent(new Event("change"));
      await flush();
    };
    await choose("A");
    await choose("B");
    pending["A"]({ agents: [CLAUDE_AGENT], names: true, terminals: mac });
    await flush();
    pending["B"]({ agents: [CLAUDE_AGENT], names: true, terminals: linux });
    await flush();
    await flush();
    const pick = document.querySelector<HTMLSelectElement>("select[name=terminal]")!;
    expect([...pick.options].map((o) => o.value)).toEqual(["terminal", "native"]);
    expect(pick.value).toBe("native");
  });

  it("keeps a pick the user changed when a late reply repaints the form", async () => {
    let dirs: (v: unknown) => void = () => {};
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return new Promise((r) => { dirs = r; });
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true, terminals: mac });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    void openNewSession();
    await flush();
    const pick = document.querySelector<HTMLSelectElement>("select[name=terminal]")!;
    expect(pick.value).toBe("terminal");
    pick.value = "iterm";
    dirs(["a"]);
    await flush();
    expect(document.querySelector<HTMLSelectElement>("select[name=terminal]")!.value).toBe("iterm");
    const model = document.querySelector<HTMLSelectElement>("select[name=model]")!;
    model.dispatchEvent(new Event("change"));
    expect(document.querySelector<HTMLSelectElement>("select[name=terminal]")!.value).toBe("iterm");
  });

  describe("opened from an item", () => {
    const dirsOf: Record<string, string[]> = { "": ["maya", "web"], Laptop: ["maya", "api"], Mini: ["api"] };
    const answer = (cmd: string, args?: { machine?: string }) => {
      if (cmd === "list_machines")
        return Promise.resolve([
          { name: "Laptop", hostname: "laptop", platform: "macos", connected: true },
          { name: "Mini", hostname: "mini", platform: "linux", connected: true },
        ]);
      if (cmd === "list_project_dirs") return Promise.resolve(dirsOf[args?.machine ?? ""] ?? []);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return Promise.resolve({ dir: "/x/dev/maya", how: "chosen" });
      return Promise.reject(new Error("unexpected " + cmd));
    };
    const value = (name: string) => document.querySelector<HTMLSelectElement | HTMLTextAreaElement>(`[name=${name}]`)!.value;
    const settle = async () => {
      for (let i = 0; i < 4; i++) await flush();
    };

    it("a preset fills the prompt and picks the item's machine and folder", async () => {
      invoke.mockImplementation(answer);
      await openNewSession({ prompt: "Rotate the token\n\nhttps://x", machine: "Laptop", path: "/Users/me/dev/maya" });
      await settle();
      expect(value("prompt")).toBe("Rotate the token\n\nhttps://x");
      expect(value("machine")).toBe("Laptop");
      expect(value("dir")).toBe("maya");
    });

    it("a preset with an unknown machine stays on this computer and lets Maya choose", async () => {
      invoke.mockImplementation(answer);
      await openNewSession({ prompt: "Rotate the token", machine: "Gone", path: "/Users/me/elsewhere" });
      await settle();
      expect(value("machine")).toBe("");
      expect(value("dir")).toBe("");
      expect(value("prompt")).toBe("Rotate the token");
    });

    it("a machine switch looks for the item's folder again", async () => {
      invoke.mockImplementation(answer);
      await openNewSession({ prompt: "p", machine: null, path: "/x/maya" });
      await settle();
      expect(value("dir")).toBe("maya");
      const machine = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
      machine.value = "Laptop";
      machine.dispatchEvent(new Event("change"));
      await settle();
      expect(value("dir")).toBe("maya");
      const again = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
      again.value = "Mini";
      again.dispatchEvent(new Event("change"));
      await settle();
      // No maya there: the assistant's usual first folder.
      expect(value("dir")).toBe("api");
    });

    it("Start waits until the form has moved to the item's machine", async () => {
      let land: (v: unknown) => void = () => undefined;
      invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "list_machines" ? new Promise((r) => (land = r)) : answer(cmd, args)));
      void openNewSession({ prompt: "Rotate the token", machine: "Laptop", path: "/x/maya" });
      await settle();
      const start = () => document.querySelector<HTMLButtonElement>("button[data-action=start]")!;
      expect(start().disabled).toBe(true);
      expect(start().title).toBe("Finding the item's machine…");
      land([{ name: "Laptop", hostname: "laptop", platform: "macos", connected: true }]);
      await settle();
      expect(value("machine")).toBe("Laptop");
      expect(start().disabled).toBe(false);
    });

    it("Start is free once the item's machine turns out not to be connected", async () => {
      let land: (v: unknown) => void = () => undefined;
      invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "list_machines" ? new Promise((r) => (land = r)) : answer(cmd, args)));
      void openNewSession({ prompt: "Rotate the token", machine: "Gone", path: null });
      await settle();
      expect(document.querySelector<HTMLButtonElement>("button[data-action=start]")!.disabled).toBe(true);
      land([]);
      await settle();
      expect(document.querySelector<HTMLButtonElement>("button[data-action=start]")!.disabled).toBe(false);
    });

    it("a form opened from an item leaves the + draft alone", async () => {
      invoke.mockImplementation(answer);
      await openNewSession();
      await settle();
      const typed = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
      typed.value = "my draft";
      closeNewSession();

      await openNewSession({ prompt: "from the item", machine: null, path: null });
      await settle();
      document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!.value = "from the item, edited";
      closeNewSession();
      await openNewSession();
      await settle();
      expect(value("prompt")).toBe("my draft");
      closeNewSession();

      await openNewSession({ prompt: "start me", machine: null, path: "/x/maya" });
      await settle();
      document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
      await settle();
      expect(invoke).toHaveBeenCalledWith("start_session", expect.objectContaining({ prompt: "start me", dir: "maya" }));
      closeNewSession();
      await openNewSession();
      await settle();
      expect(value("prompt")).toBe("my draft");
      // The draft is module state: empty it for the other tests.
      document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!.value = "";
    });

    describe("with Send to", () => {
      const card = (sessionId: string, over: Partial<Card>): Card =>
        ({ sessionId, pid: 1, name: "c", cwd: "/d/maya", state: "idle", stateSince: 0, snippet: "", awaiting: null, hasInbox: false, harness: "claude-code", pr: null, context: null, ...over }) as Card;
      const s1 = card("s1", { name: "maya-fix", pr: { number: 110, url: "https://github.com/o/maya/pull/110", state: "open" } as Card["pr"] });
      const s2 = card("s2", { name: "docs", state: "awaiting" });
      const sendTo = (over: Partial<SendTo> = {}): SendTo => ({ sessions: [s1, s2], picked: "s1", newLabel: "New session", ...over });
      const preset = (over: Partial<SendTo> = {}) => ({ prompt: "Rotate the token", machine: null, path: "/x/maya", sendTo: sendTo(over) });
      const pick = () => document.querySelector<HTMLSelectElement>("select[name=sendTo]")!;
      const button = () => document.querySelector<HTMLButtonElement>(".newsession__actions button")!;
      const choose = (v: string) => {
        pick().value = v;
        pick().dispatchEvent(new Event("change"));
      };

      it("Send to lists the sessions, the fitting one chosen, and hides the new-session fields", async () => {
        invoke.mockImplementation(answer);
        await openNewSession(preset());
        await settle();
        const options = [...pick().options];
        expect(options.map((o) => o.textContent)).toEqual(["maya-fix · idle · PR #110", "docs · awaiting a decision", "New session"]);
        expect(pick().value).toBe("s1");
        expect(options[1].disabled).toBe(true);
        expect(options[1].title).toBe("Answer its question first");
        expect(document.querySelector("select[name=machine]")).toBeNull();
        expect(document.querySelector("select[name=dir]")).toBeNull();
        expect(document.querySelector("input[name=name]")).toBeNull();
        expect(document.querySelector("select[name=model]")).toBeNull();
        expect(document.querySelector("input[name=worktree]")).toBeNull();
        expect(value("prompt")).toBe("Rotate the token");
        expect(button().textContent).toBe("Send");
        expect(button().disabled).toBe(false);
      });

      it("Send is named and shows the spinner 150 ms into send_reply", async () => {
        invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "send_reply" ? new Promise(() => {}) : answer(cmd, args)));
        await openNewSession(preset());
        await settle();
        expect(button().getAttribute("data-pending")).toBe("new-send");
        vi.useFakeTimers();
        try {
          button().click();
          await vi.advanceTimersByTimeAsync(150);
          expect(button().classList.contains("is-pending")).toBe(true);
        } finally {
          vi.useRealTimers();
        }
      });

      it("Send types the prompt into the chosen session", async () => {
        let sent: (v: unknown) => void = () => undefined;
        invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "send_reply" ? new Promise((r) => (sent = r)) : answer(cmd, args)));
        await openNewSession(preset());
        await settle();
        button().click();
        expect(invoke).toHaveBeenCalledWith("send_reply", { sessionId: "s1", text: "Rotate the token", attachments: [] });
        expect(invoke).not.toHaveBeenCalledWith("start_session", expect.anything());
        expect(document.querySelector(".modal")).not.toBeNull();
        sent("typed");
        await settle();
        expect(document.getElementById("toast")!.textContent).toBe("Sent to maya-fix");
        expect(document.querySelector(".modal")).toBeNull();
      });

      it("a failed send keeps the form open with the error", async () => {
        invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "send_reply" ? Promise.reject("Session is no longer running.") : answer(cmd, args)));
        await openNewSession(preset());
        await settle();
        button().click();
        await settle();
        expect(document.querySelector(".modal__status")?.textContent).toBe("Session is no longer running.");
        expect(document.querySelector(".modal")).not.toBeNull();
        expect([...pick().options].map((o) => o.value)).toEqual(["s1", "s2", ""]);
        expect(button().textContent).toBe("Send");
        expect(button().disabled).toBe(false);
      });

      it("New session gives back today's form", async () => {
        invoke.mockImplementation(answer);
        await openNewSession(preset());
        await settle();
        choose("");
        await settle();
        expect(document.querySelector("select[name=machine]")).not.toBeNull();
        expect(value("dir")).toBe("maya");
        expect(document.querySelector("input[name=name]")).not.toBeNull();
        expect(value("prompt")).toBe("Rotate the token");
        expect(button().textContent).toBe("Start");
        button().click();
        await settle();
        expect(invoke).toHaveBeenCalledWith("start_session", expect.objectContaining({ prompt: "Rotate the token", dir: "maya" }));
        expect(invoke).not.toHaveBeenCalledWith("send_reply", expect.anything());
      });

      it("New review session shows only Start, calls onNew and closes", async () => {
        // The agents never land: a review needs none of the new-session fields.
        invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "list_agents" ? new Promise(() => undefined) : answer(cmd, args)));
        const onNew = vi.fn();
        await openNewSession(preset({ newLabel: "New review session", onNew }));
        await settle();
        expect([...pick().options].map((o) => o.textContent).pop()).toBe("New review session");
        choose("");
        await settle();
        for (const q of ["select[name=machine]", "select[name=dir]", "input[name=name]", "textarea[name=prompt]", "select[name=model]", "input[name=worktree]"]) expect(document.querySelector(q)).toBeNull();
        expect(button().textContent).toBe("Start");
        expect(button().disabled).toBe(false);
        button().click();
        await settle();
        expect(onNew).toHaveBeenCalledTimes(1);
        expect(document.querySelector(".modal")).toBeNull();
        expect(invoke).not.toHaveBeenCalledWith("start_session", expect.anything());
      });

      it("New review session waits for Maya's check", async () => {
        invoke.mockImplementation(answer);
        const onNew = vi.fn();
        let land: (v: { session: string; why: string } | null) => void = () => undefined;
        const check = new Promise<{ session: string; why: string } | null>((r) => (land = r));
        await openNewSession(preset({ newLabel: "New review session", onNew, picked: null, check }));
        await settle();
        expect(pick().value).toBe("");
        expect(button().textContent).toBe("Start");
        expect(button().disabled).toBe(true);
        expect(button().title).toBe("Maya is checking…");
        button().click();
        expect(onNew).not.toHaveBeenCalled();
        land(null);
        await settle();
        expect(button().disabled).toBe(false);
        expect(button().title).toBe("");
      });

      it("Maya is checking holds Send until the check lands, then picks its answer", async () => {
        invoke.mockImplementation(answer);
        let land: (v: { session: string; why: string } | null) => void = () => undefined;
        const check = new Promise<{ session: string; why: string } | null>((r) => (land = r));
        await openNewSession(preset({ picked: null, check }));
        await settle();
        expect(pick().value).toBe("");
        expect(document.querySelector(".modal__status")?.textContent).toBe("Maya is checking…");
        expect(button().disabled).toBe(true);
        land({ session: "s1", why: "It is on PR #110" });
        await settle();
        expect(pick().value).toBe("s1");
        expect(document.querySelector(".newsession__hint")?.textContent).toBe("It is on PR #110");
        expect(document.querySelector(".modal__status")).toBeNull();
        expect(button().textContent).toBe("Send");
        expect(button().disabled).toBe(false);
      });

      it("a check that names an awaiting or unlisted session changes nothing", async () => {
        invoke.mockImplementation(answer);
        await openNewSession(preset({ picked: null, check: Promise.resolve({ session: "s2", why: "no" }) }));
        await settle();
        expect(pick().value).toBe("");
        await openNewSession(preset({ picked: null, check: Promise.resolve({ session: "gone", why: "no" }) }));
        await settle();
        expect(pick().value).toBe("");
        await openNewSession(preset({ picked: null, check: Promise.reject(new Error("brain down")) }));
        await settle();
        expect(pick().value).toBe("");
        expect(button().disabled).toBe(false);
      });

      it("a late check does not override the user's choice", async () => {
        invoke.mockImplementation(answer);
        let land: (v: { session: string; why: string } | null) => void = () => undefined;
        const check = new Promise<{ session: string; why: string } | null>((r) => (land = r));
        await openNewSession(preset({ picked: "s1", check }));
        await settle();
        choose("");
        await settle();
        land({ session: "s1", why: "It is on PR #110" });
        await settle();
        expect(pick().value).toBe("");
        expect(document.querySelector("select[name=dir]")).not.toBeNull();
        expect(document.querySelector(".newsession__hint")?.textContent ?? "").not.toContain("PR #110");
      });

      describe("a choice made while Maya checks does not wait for her", () => {
        let land: (v: { session: string; why: string } | null) => void = () => undefined;
        const pending = () => new Promise<{ session: string; why: string } | null>((r) => (land = r));

        it("another session: Send at once, and the late answer changes nothing", async () => {
          let sent: (v: unknown) => void = () => undefined;
          invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "send_reply" ? new Promise((r) => (sent = r)) : answer(cmd, args)));
          const s3 = card("s3", { name: "web" });
          await openNewSession(preset({ sessions: [s1, s2, s3], picked: "s1", check: pending() }));
          await settle();
          expect(button().disabled).toBe(true);
          choose("s3");
          await settle();
          expect(button().textContent).toBe("Send");
          expect(button().disabled).toBe(false);
          expect(button().title).toBe("");
          button().click();
          expect(invoke).toHaveBeenCalledWith("send_reply", { sessionId: "s3", text: "Rotate the token", attachments: [] });
          land({ session: "s1", why: "It is on PR #110" });
          await settle();
          expect(pick().value).toBe("s3");
          expect(document.querySelector(".newsession__hint")?.textContent ?? "").not.toContain("PR #110");
          expect(invoke.mock.calls.filter(([c]) => c === "send_reply")).toHaveLength(1);
          sent("typed");
          await settle();
          expect(document.getElementById("toast")!.textContent).toBe("Sent to web");
        });

        it("New session: Start at once, and the late answer changes nothing", async () => {
          invoke.mockImplementation(answer);
          await openNewSession(preset({ picked: "s1", check: pending() }));
          await settle();
          choose("");
          await settle();
          expect(button().textContent).toBe("Start");
          expect(button().disabled).toBe(false);
          button().click();
          await settle();
          expect(invoke).toHaveBeenCalledWith("start_session", expect.objectContaining({ prompt: "Rotate the token" }));
          land({ session: "s1", why: "It is on PR #110" });
          await settle();
          expect(invoke).not.toHaveBeenCalledWith("send_reply", expect.anything());
          expect(invoke.mock.calls.filter(([c]) => c === "start_session")).toHaveLength(1);
        });

        it("New review session: Start at once, and the late answer changes nothing", async () => {
          invoke.mockImplementation(answer);
          const onNew = vi.fn();
          await openNewSession(preset({ newLabel: "New review session", onNew, picked: "s1", check: pending() }));
          await settle();
          choose("");
          await settle();
          expect(button().textContent).toBe("Start");
          expect(button().disabled).toBe(false);
          expect(button().title).toBe("");
          button().click();
          expect(onNew).toHaveBeenCalledTimes(1);
          land({ session: "s1", why: "It is on PR #110" });
          await settle();
          expect(onNew).toHaveBeenCalledTimes(1);
          expect(document.querySelector(".modal")).toBeNull();
          expect(invoke).not.toHaveBeenCalledWith("send_reply", expect.anything());
        });
      });

      it("keeps the chosen session when the item's machine list lands late", async () => {
        let land: (v: unknown) => void = () => undefined;
        invoke.mockImplementation((cmd: string, args?: { machine?: string }) => (cmd === "list_machines" ? new Promise((r) => (land = r)) : answer(cmd, args)));
        void openNewSession({ ...preset(), machine: "Laptop" });
        await settle();
        // Sending needs no machine: Send is free while the machine list is pending.
        expect(button().disabled).toBe(false);
        land([{ name: "Laptop", hostname: "laptop", platform: "macos", connected: true }]);
        await settle();
        expect(pick().value).toBe("s1");
        expect(document.querySelector("select[name=machine]")).toBeNull();
        choose("");
        await settle();
        expect(value("machine")).toBe("Laptop");
        expect(value("dir")).toBe("maya");
      });
    });
  });
});

describe("New session after a start that failed while shown", () => {
  afterEach(() => vi.useRealTimers());
  it("a second click in the hold neither starts again nor leaves the form busy", async () => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
    let fail: (e: string) => void = () => undefined;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return new Promise((_, rej) => { fail = rej; });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    document.querySelector<HTMLSelectElement>("select[name=dir]")!.value = "a";
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    const start = () => document.querySelector<HTMLButtonElement>("button[data-action=start]")!;
    vi.useFakeTimers();
    start().click();
    await vi.advanceTimersByTimeAsync(150);
    fail("boom");
    await vi.advanceTimersByTimeAsync(0);
    start().disabled = false;
    start().click();
    expect(invoke.mock.calls.filter((c) => c[0] === "start_session")).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(400);
    expect(start().disabled).toBe(false);
    expect(start().textContent).toBe("Start");
  });
});

describe("New session buttons while they wait", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
  });
  afterEach(() => {
    vi.useRealTimers();
    closeNewSession();
  });

  it("Start is named and shows the spinner 150 ms into start_session, also after a repaint", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true });
      if (cmd === "start_session") return new Promise(() => {});
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    document.querySelector<HTMLSelectElement>("select[name=dir]")!.value = "a";
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    const start = () => document.querySelector<HTMLButtonElement>("button[data-action=start]")!;
    expect(start().getAttribute("data-pending")).toBe("new-start");
    vi.useFakeTimers();
    start().click();
    await vi.advanceTimersByTimeAsync(150);
    expect(start().classList.contains("is-pending")).toBe(true);
    expect(start().disabled).toBe(true);
    // A repaint (an option changing) keeps the mark.
    const sel = document.querySelector<HTMLSelectElement>("select[name=model]")!;
    sel.dispatchEvent(new Event("change"));
    await vi.advanceTimersByTimeAsync(0);
    expect(start().classList.contains("is-pending")).toBe(true);
  });
});

afterEach(() => resetPendingForTests());

describe("New session custom agents", () => {
  const codex = { harness: "codex", models: [{ id: "gpt-5.5", label: "GPT-5.5", efforts: ["low"] }], efforts: ["low"], modes: ["read-only"] };
  const max = { id: "c1", command: "claude-max", kind: "claude-code", configDir: "/Users/me/.claude-max" };
  const work = { id: "c2", command: "codex-work", kind: "codex" };
  const agentSelect = () => document.querySelector<HTMLSelectElement>("select[name=agent]");
  const labels = () => [...agentSelect()!.options].map((o) => o.textContent);
  const picked = () => {
    const s = agentSelect()!;
    return s.options[s.selectedIndex]?.value;
  };
  const pick = async (value: string) => {
    const s = agentSelect()!;
    s.value = value;
    s.dispatchEvent(new Event("change"));
    await flush();
  };

  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
  });
  afterEach(() => {
    closeNewSession();
    document.querySelector<HTMLButtonElement>(".customagent button[data-action=cancel]")?.click();
  });

  it("the agent select lists custom agents and Custom… on this machine", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true, custom: [max] });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    expect(labels()).toEqual(["Claude Code", "claude-max · Claude Code", "Custom…"]);
    expect(picked()).toBe("claude-code");
  });

  it("shows Custom… alone beside Claude Code, since it is a choice", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true, custom: [] });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    expect(labels()).toEqual(["Claude Code", "Custom…"]);
  });

  it("the phone's form offers no Custom…", async () => {
    setLocalMachine(false);
    try {
      invoke.mockImplementation((cmd: string, args?: { machine?: string }) => {
        if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop", platform: "macos", connected: true }, { name: "mini", hostname: "mini", platform: "linux", connected: true }]);
        if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
        // The laptop's Maya lists its custom agents; the mini's is older and sends none.
        if (cmd === "list_agents") return Promise.resolve(args?.machine === "laptop" ? { agents: [CLAUDE_AGENT], names: true, custom: [max] } : { agents: [CLAUDE_AGENT], names: true });
        if (cmd === "get_config") return Promise.resolve({});
        return Promise.reject(new Error("unexpected " + cmd));
      });
      await openNewSession();
      await flush();
      await flush();
      expect(labels()).toEqual(["Claude Code", "claude-max · Claude Code"]);
      const machine = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
      machine.value = "mini";
      machine.dispatchEvent(new Event("change"));
      await flush();
      await flush();
      // Claude Code alone is no choice.
      expect(agentSelect()).toBeNull();
    } finally {
      setLocalMachine(true);
    }
  });

  it("offers no Custom… for another machine", async () => {
    invoke.mockImplementation((cmd: string, args?: { machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop", platform: "macos", connected: true }]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve(args?.machine === "laptop" ? { agents: [CLAUDE_AGENT], names: true, custom: [work] } : { agents: [CLAUDE_AGENT], names: true, custom: [max] });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const machine = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    machine.value = "laptop";
    machine.dispatchEvent(new Event("change"));
    await flush();
    await flush();
    expect(labels()).toEqual(["Claude Code", "codex-work · Codex"]);
  });

  it("a custom pick sends its id and kind", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT, codex], names: true, custom: [work] });
      if (cmd === "start_session") return new Promise(() => {});
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    await pick("custom:c2");
    expect(picked()).toBe("custom:c2");
    // The options follow the agent's kind: Codex's models.
    const model = document.querySelector<HTMLSelectElement>("select[name=model]")!;
    expect([...model.options].map((o) => o.value)).toEqual(["", "gpt-5.5"]);
    document.querySelector<HTMLSelectElement>("select[name=dir]")!.value = "a";
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(invoke).toHaveBeenCalledWith("start_session", { dir: "a", prompt: "fix ci", options: expect.objectContaining({ agent: "codex", custom: "c2" }), machine: "" });
  });

  it("a built-in pick sends no custom id", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT, codex], names: true, custom: [work] });
      if (cmd === "start_session") return new Promise(() => {});
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    await pick("custom:c2");
    await pick("codex");
    document.querySelector<HTMLSelectElement>("select[name=dir]")!.value = "a";
    const ta = document.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "fix ci";
    ta.dispatchEvent(new Event("input"));
    document.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    const call = invoke.mock.calls.find(([cmd]) => cmd === "start_session")!;
    expect((call[1] as { options: Record<string, unknown> }).options.agent).toBe("codex");
    expect("custom" in (call[1] as { options: Record<string, unknown> }).options).toBe(false);
  });

  it("the board note shows for a custom Claude agent with its own config folder", async () => {
    const plain = { id: "c3", command: "claude-work", kind: "claude-code" };
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true, custom: [max, plain] });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    const note = () => document.querySelector(".newsession__board-note")?.textContent ?? null;
    expect(note()).toBeNull();
    await pick("custom:c1");
    expect(note()).toBe("Sessions started with claude-max won't show on the board yet.");
    await pick("custom:c3");
    expect(note()).toBeNull();
  });

  it("cancelling the Custom form goes back to the previous agent", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT, codex], names: true, custom: [] });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    await pick("codex");
    await pick("new-custom");
    expect(document.querySelector(".customagent")).not.toBeNull();
    // The New session form stays as it was under the Custom form.
    expect(picked()).toBe("codex");
    // Escape closes the Custom form only.
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await flush();
    expect(document.querySelector(".customagent")).toBeNull();
    expect(document.querySelector("select[name=agent]")).not.toBeNull();
    expect(picked()).toBe("codex");
    expect(invoke).not.toHaveBeenCalledWith("save_custom_agent", expect.anything());
  });

  it("opens on Maya's custom agent when this machine lists it", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT, codex], names: true, custom: [max, work] });
      if (cmd === "get_config") return Promise.resolve({ agent: "claude-code", agentCustom: "c1" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    expect(picked()).toBe("custom:c1");
    expect(document.querySelector(".newsession__board-note")?.textContent).toBe("Sessions started with claude-max won't show on the board yet.");
  });

  it("opens on the brain's kind when this machine does not list its custom agent", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT, codex], names: true, custom: [max] });
      if (cmd === "get_config") return Promise.resolve({ agent: "codex", agentCustom: "gone" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    expect(picked()).toBe("codex");
  });

  it("opens on the brain's kind on another machine, even one listing the same id", async () => {
    invoke.mockImplementation((cmd: string, args?: { machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop", platform: "macos", connected: true }]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      // The laptop's c2 is its own agent, not this machine's brain.
      if (cmd === "list_agents") return Promise.resolve(args?.machine === "laptop" ? { agents: [CLAUDE_AGENT, codex], names: true, custom: [work] } : { agents: [CLAUDE_AGENT, codex], names: true, custom: [work] });
      if (cmd === "get_config") return Promise.resolve({ agent: "codex", agentCustom: "c2" });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    expect(picked()).toBe("custom:c2");
    const machine = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    machine.value = "laptop";
    machine.dispatchEvent(new Event("change"));
    await flush();
    await flush();
    expect(picked()).toBe("codex");
  });

  it("a late repaint leaves the focus in the Custom form", async () => {
    let dirs: (v: string[]) => void = () => {};
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return new Promise((r) => { dirs = r; });
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true, custom: [] });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    void openNewSession();
    await flush();
    await pick("new-custom");
    const command = document.querySelector<HTMLInputElement>(".customagent input[name=command]")!;
    expect(document.activeElement).toBe(command);
    dirs(["a"]);
    await flush();
    await flush();
    expect(document.querySelector("select[name=dir] option[value=a]")).not.toBeNull();
    expect(document.activeElement).toBe(command);
  });

  it("still puts the focus in the Prompt when opened from a button", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT], names: true, custom: [] });
      return Promise.reject(new Error("unexpected " + cmd));
    });
    const plus = document.createElement("button");
    document.body.append(plus);
    plus.focus();
    await openNewSession();
    await flush();
    expect(document.activeElement).toBe(document.querySelector("textarea[name=prompt]"));
    plus.remove();
  });

  it("saving the Custom form lists the agents again and picks the new one", async () => {
    let custom: unknown[] = [];
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["a"]);
      if (cmd === "list_agents") return Promise.resolve({ agents: [CLAUDE_AGENT, codex], names: true, custom });
      if (cmd === "save_custom_agent") {
        custom = [work];
        return Promise.resolve({ agent: work });
      }
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openNewSession();
    await flush();
    await pick("new-custom");
    const input = document.querySelector<HTMLInputElement>(".customagent input[name=command]")!;
    input.value = "codex-work";
    document.querySelector<HTMLButtonElement>(".customagent button[data-action=save]")!.click();
    await flush();
    await flush();
    await flush();
    expect(document.querySelector(".customagent")).toBeNull();
    expect(labels()).toEqual(["Claude Code", "Codex", "codex-work · Codex", "Custom…"]);
    expect(picked()).toBe("custom:c2");
  });
});
