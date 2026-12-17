import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetPendingForTests } from "./pending";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

import { setLocalMachine } from "./machines";
import { closeResume, openResume, openResumeAt, renderResume } from "./resume";
import { setNativeOpener } from "./nativeopen";

const NOW = Date.parse("2026-09-29T11:00:00Z");
const handlers = () => ({ onDir: vi.fn(), onResume: vi.fn(), onClose: vi.fn(), onOpenSettings: vi.fn(), onMachine: vi.fn(), onAgent: vi.fn() });
const base = {
  dirs: ["eye", "maya"],
  dir: null,
  sessions: [],
  loading: false,
  status: null,
  needsSetup: false,
  machines: [{ name: "This Mac", value: "" }],
  machine: "",
  agents: [{ harness: "claude-code" as const, models: [], efforts: [], modes: [] }],
  agent: "claude-code" as const,
  customAgents: [],
  agentReady: true,
  terminals: null,
  terminal: null,
};
const twoMachines = [{ name: "This Mac", value: "" }, { name: "laptop", value: "laptop" }];
const flush = () => new Promise((r) => setTimeout(r, 0));

const linuxTerminals = { platform: "linux", choices: ["terminal" as const, "native" as const], default: "native" as const };

describe("renderResume", () => {
  it("shows the Terminal pick only when the machine lists terminals", () => {
    const el = renderResume({ ...base, terminals: linuxTerminals, terminal: "native" }, handlers(), NOW);
    expect([...el.querySelectorAll<HTMLOptionElement>("select[name=terminal] option")].map((o) => o.textContent)).toEqual(["Terminal (tmux)", "Native"]);
    expect(renderResume(base, handlers(), NOW).querySelector("select[name=terminal]")).toBeNull();
  });

  it("asks for a directory first, with no 'let Claude choose' entry, and reports the pick", () => {
    const h = handlers();
    const el = renderResume(base, h, NOW);
    const select = el.querySelector<HTMLSelectElement>("select[name=dir]")!;
    expect([...select.options].map((o) => o.textContent)).toEqual(["Choose a directory…", "eye", "maya"]);
    expect(el.querySelector(".resume__hint")?.textContent).toContain("Pick a directory");
    select.value = "maya";
    select.dispatchEvent(new Event("change"));
    expect(h.onDir).toHaveBeenCalledWith("maya");
  });

  it("lists sessions newest first with title and age, disables running ones, and resumes on click", () => {
    const h = handlers();
    const sessions = [
      { id: "a1", title: "Add resume button", lastActiveMs: NOW - 120_000, running: false },
      { id: "b2", title: "Live one", lastActiveMs: NOW - 3_600_000, running: true },
    ];
    const el = renderResume({ ...base, dir: "maya", sessions }, h, NOW);
    const rows = el.querySelectorAll<HTMLButtonElement>("button[data-action=resume]");
    expect(rows.length).toBe(2);
    expect(rows[0].querySelector(".resume__title")?.textContent).toBe("Add resume button");
    expect(rows[0].querySelector(".resume__age")?.textContent).toBe("2m ago");
    expect(rows[0].disabled).toBe(false);
    expect(rows[1].disabled).toBe(true);
    expect(rows[1].querySelector(".resume__chip")?.textContent).toBe("running");
    rows[1].click();
    expect(h.onResume).not.toHaveBeenCalled();
    rows[0].click();
    expect(h.onResume).toHaveBeenCalledWith("maya", "a1");
  });

  it("shows loading, empty and setup states", () => {
    const h = handlers();
    expect(renderResume({ ...base, dir: "maya", loading: true }, h, NOW).querySelector(".resume__hint")?.textContent).toContain("Loading");
    expect(renderResume({ ...base, dir: "maya", sessions: [] }, h, NOW).querySelector(".resume__hint")?.textContent).toContain("No sessions");
    const setup = renderResume({ ...base, needsSetup: true }, h, NOW);
    expect(setup.querySelector("select")).toBeNull();
    setup.querySelector<HTMLButtonElement>("button[data-action=open-settings]")!.click();
    expect(h.onOpenSettings).toHaveBeenCalled();
  });

  it("renders no Machine picker with a single machine", () => {
    const el = renderResume(base, handlers(), NOW);
    expect(el.querySelector("select[name=machine]")).toBeNull();
  });

  it("offers a Machine picker before the folder select when more than one machine is known", () => {
    const h = handlers();
    const el = renderResume({ ...base, machines: twoMachines, machine: "" }, h, NOW);
    const sel = el.querySelector<HTMLSelectElement>("select[name=machine]")!;
    expect([...sel.options].map((o) => [o.value, o.textContent])).toEqual([["", "This Mac"], ["laptop", "laptop"]]);
    expect(sel.value).toBe("");
    sel.value = "laptop";
    sel.dispatchEvent(new Event("change"));
    expect(h.onMachine).toHaveBeenCalledWith("laptop");
  });

  it("passes the selected machine to onResume", () => {
    const h = handlers();
    const sessions = [{ id: "a1", title: "T", lastActiveMs: NOW - 1000, running: false }];
    const el = renderResume({ ...base, machines: twoMachines, machine: "laptop", dir: "maya", sessions }, h, NOW);
    el.querySelector<HTMLButtonElement>("button[data-action=resume]")!.click();
    expect(h.onResume).toHaveBeenCalledWith("maya", "a1");
  });

  it("offers an Agent field when the machine has more than one, defaulting to the given agent", () => {
    const h = handlers();
    const agents = [{ harness: "claude-code" as const, models: [], efforts: [], modes: [] }, { harness: "codex" as const, models: [], efforts: [], modes: [] }];
    expect(renderResume(base, h, NOW).querySelector("select[name=agent]")).toBeNull();
    const el = renderResume({ ...base, agents, agent: "codex" }, h, NOW);
    const select = el.querySelector<HTMLSelectElement>("select[name=agent]")!;
    expect([...select.options].map((o) => o.textContent)).toEqual(["Claude Code", "Codex"]);
    expect(select.value).toBe("codex");
    select.value = "claude-code";
    select.dispatchEvent(new Event("change"));
    expect(h.onAgent).toHaveBeenCalledWith("claude-code");
  });

  it("without a local machine shows the lone assistant, and asks to pair when there is none", () => {
    setLocalMachine(false);
    try {
      const one = renderResume({ ...base, machines: [{ name: "laptop", value: "laptop" }], machine: "laptop" }, handlers(), NOW);
      expect([...one.querySelectorAll<HTMLOptionElement>("select[name=machine] option")].map((o) => o.textContent)).toEqual(["laptop"]);
      const h = handlers();
      const none = renderResume({ ...base, machines: [], machine: "", noMachines: true }, h, NOW);
      expect(none.textContent).toContain("Pair an assistant first.");
      expect(none.querySelector("select[name=dir]")).toBeNull();
      expect(none.querySelector("textarea[name=prompt]")).toBeNull();
      none.querySelector<HTMLButtonElement>("button[data-action=open-settings]")!.click();
      expect(h.onOpenSettings).toHaveBeenCalled();
    } finally {
      setLocalMachine(true);
    }
  });
});

describe("resume flow", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div><div id="toast" class="toast" hidden></div>';
    invoke.mockReset();
    localStorage.clear();
  });
  afterEach(() => closeResume());

  describe("custom agents", () => {
    const max = { id: "agent-1", command: "claude-max", kind: "claude-code" };
    const claude = { harness: "claude-code", models: [], efforts: [], modes: [] };
    const setup = (reply: Record<string, unknown>) =>
      invoke.mockImplementation((cmd: string) => {
        if (cmd === "list_machines") return Promise.resolve([]);
        if (cmd === "get_config") return Promise.resolve({ agent: null });
        if (cmd === "list_agents") return Promise.resolve({ agents: [claude], names: true, ...reply });
        if (cmd === "list_project_dirs") return Promise.resolve(["maya"]);
        if (cmd === "list_resumable_sessions") return Promise.resolve([{ id: "a1", title: "T", lastActiveMs: 1, running: false }]);
        if (cmd === "resume_session") return Promise.resolve();
        return Promise.reject(new Error("unexpected " + cmd));
      });
    const agentOptions = () => [...document.querySelectorAll<HTMLOptionElement>("select[name=agent] option")].map((o) => o.textContent);

    it("the agent list offers the machine's custom agents after the built-in ones", async () => {
      setup({ custom: [max], customResume: true });
      await openResume();
      await flush();
      expect(agentOptions()).toEqual(["Claude Code", "claude-max · Claude Code"]);
    });

    it("picking a custom agent lists and resumes with it", async () => {
      setup({ custom: [max], customResume: true });
      await openResume();
      await flush();
      const dir = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
      dir.value = "maya";
      dir.dispatchEvent(new Event("change"));
      await flush();
      const agent = document.querySelector<HTMLSelectElement>("select[name=agent]")!;
      agent.value = "custom:agent-1";
      agent.dispatchEvent(new Event("change"));
      await flush();
      expect(invoke).toHaveBeenCalledWith("list_resumable_sessions", { dir: "maya", machine: "", agent: "claude-code", custom: "agent-1" });
      document.querySelector<HTMLButtonElement>("button[data-action=resume]")!.click();
      await flush();
      expect(invoke).toHaveBeenCalledWith("resume_session", { dir: "maya", sessionId: "a1", machine: "", agent: "claude-code", custom: "agent-1" });
    });

    it("a machine that cannot resume with custom agents offers none", async () => {
      setup({ custom: [max] });
      await openResume();
      await flush();
      expect(document.querySelector("select[name=agent]")).toBeNull();
    });
  });

  it("resumes in the picked terminal, and sends none when the machine lists none", async () => {
    const reply = (terminals?: unknown) => (cmd: string, args: { dir?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true, terminals });
      if (cmd === "list_project_dirs") return Promise.resolve(["maya"]);
      if (cmd === "list_resumable_sessions") return Promise.resolve(args.dir === "maya" ? [{ id: "a1", title: "T", lastActiveMs: 1, running: false }] : []);
      if (cmd === "resume_session") return Promise.resolve();
      return Promise.reject(new Error("unexpected " + cmd));
    };
    invoke.mockImplementation(reply(linuxTerminals));
    await openResume();
    await flush();
    const dir = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    dir.value = "maya";
    dir.dispatchEvent(new Event("change"));
    await flush();
    expect(document.querySelector<HTMLSelectElement>("select[name=terminal]")!.value).toBe("native");
    const pick = document.querySelector<HTMLSelectElement>("select[name=terminal]")!;
    pick.value = "terminal";
    pick.dispatchEvent(new Event("change"));
    document.querySelector<HTMLButtonElement>("button[data-action=resume]")!.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("resume_session", { dir: "maya", sessionId: "a1", machine: "", agent: "claude-code", terminal: "terminal" });
    closeResume();
    invoke.mockReset();
    invoke.mockImplementation(reply(undefined));
    await openResume();
    await flush();
    expect(document.querySelector("select[name=terminal]")).toBeNull();
  });

  it("loads directories, then sessions for the chosen one, resumes on click and remembers the directory", async () => {
    invoke.mockImplementation((cmd: string, args: { dir?: string; machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      if (cmd === "list_project_dirs") return Promise.resolve(["eye", "maya"]);
      if (cmd === "list_resumable_sessions") return Promise.resolve(args.dir === "maya" ? [{ id: "a1", title: "T", lastActiveMs: 1, running: false }] : []);
      if (cmd === "resume_session") return Promise.resolve();
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    expect(invoke).toHaveBeenCalledWith("list_project_dirs", { machine: "" });
    const select = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    select.value = "maya";
    select.dispatchEvent(new Event("change"));
    await flush();
    expect(invoke).toHaveBeenCalledWith("list_resumable_sessions", { dir: "maya", machine: "", agent: "claude-code" });
    const row = document.querySelector<HTMLButtonElement>("button[data-action=resume]")!;
    row.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("resume_session", { dir: "maya", sessionId: "a1", machine: "", agent: "claude-code" });
    expect(document.querySelector(".modal")).toBeNull();
    await openResume();
    await flush();
    expect(document.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("maya");
    expect(invoke).toHaveBeenLastCalledWith("list_resumable_sessions", { dir: "maya", machine: "", agent: "claude-code" });
  });

  it("opens a Native session it resumed at once", async () => {
    const opened: [number, string][] = [];
    setNativeOpener((term, dir) => opened.push([term, dir]));
    invoke.mockImplementation((cmd: string, args: { dir?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      if (cmd === "list_project_dirs") return Promise.resolve(["eye", "maya"]);
      if (cmd === "list_resumable_sessions") return Promise.resolve(args.dir === "maya" ? [{ id: "a1", title: "T", lastActiveMs: 1, running: false }] : []);
      if (cmd === "resume_session") return Promise.resolve(6);
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    const select = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    select.value = "maya";
    select.dispatchEvent(new Event("change"));
    await flush();
    document.querySelector<HTMLButtonElement>("button[data-action=resume]")!.click();
    await flush();
    setNativeOpener(null);
    expect(opened).toEqual([[6, "maya"]]);
  });

  it("shows the setup hint when no projects directory is set", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      return cmd === "list_project_dirs" ? Promise.reject("Set a projects directory in Settings first.") : Promise.reject("x");
    });
    await openResume();
    await flush();
    expect(document.querySelector(".modal__setup")).not.toBeNull();
  });

  it("offers a Machine picker once list_machines reports a connected assistant, and reloads dirs for it", async () => {
    invoke.mockImplementation((cmd: string, args: { dir?: string; machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      if (cmd === "list_project_dirs") return Promise.resolve(args.machine ? ["remote-proj"] : ["eye", "maya"]);
      if (cmd === "list_resumable_sessions") return Promise.resolve([]);
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    const machineSel = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    expect([...machineSel.options].map((o) => o.textContent)).toEqual(["This Mac", "laptop"]);
    machineSel.value = "laptop";
    machineSel.dispatchEvent(new Event("change"));
    await flush();
    // Not toHaveBeenLastCalledWith: loadAgents's own get_config/list_agents calls race this and may land last.
    expect(invoke).toHaveBeenCalledWith("list_project_dirs", { machine: "laptop" });
    expect([...document.querySelectorAll<HTMLOptionElement>("select[name=dir] option")].map((o) => o.textContent)).toEqual(["Choose a directory…", "remote-proj"]);
  });

  it("keeps the Machine picker when this Mac has no projects directory, and lists a chosen assistant's folders", async () => {
    invoke.mockImplementation((cmd: string, args: { dir?: string; machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      if (cmd === "list_project_dirs") return args.machine ? Promise.resolve(["remote-proj"]) : Promise.reject("Set a projects directory in Settings first.");
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    expect(document.querySelector(".modal__setup")).not.toBeNull();
    const machineSel = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    expect([...machineSel.options].map((o) => o.textContent)).toEqual(["This Mac", "laptop"]);
    machineSel.value = "laptop";
    machineSel.dispatchEvent(new Event("change"));
    await flush();
    expect(document.querySelector(".modal__setup")).toBeNull();
    expect([...document.querySelectorAll<HTMLOptionElement>("select[name=dir] option")].map((o) => o.textContent)).toEqual(["Choose a directory…", "remote-proj"]);
    // Back on this Mac, the setup hint returns.
    const again = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    again.value = "";
    again.dispatchEvent(new Event("change"));
    await flush();
    expect(document.querySelector(".modal__setup")?.textContent).toContain("Set a projects directory in Settings first.");
  });

  it("says to set the projects directory on the assistant when a remote machine lists no folders", async () => {
    invoke.mockImplementation((cmd: string, args: { dir?: string; machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      if (cmd === "list_project_dirs") return Promise.resolve(args.machine ? [] : ["eye"]);
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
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

  it("ignores a local session list that arrives after another machine was chosen", async () => {
    let answerLocal: (v: unknown) => void = () => {};
    invoke.mockImplementation((cmd: string, args: { dir?: string; machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "laptop.local", platform: "macos", connected: true }]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      if (cmd === "list_project_dirs") return Promise.resolve(["maya"]);
      if (cmd === "list_resumable_sessions") {
        if (args.machine) return Promise.resolve([{ id: "remote-1", title: "On laptop", lastActiveMs: 1, running: false }]);
        return new Promise((r) => (answerLocal = r));
      }
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    const pick = (dir: string) => {
      const select = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
      select.value = dir;
      select.dispatchEvent(new Event("change"));
    };
    pick("maya");
    await flush();
    const machineSel = document.querySelector<HTMLSelectElement>("select[name=machine]")!;
    machineSel.value = "laptop";
    machineSel.dispatchEvent(new Event("change"));
    await flush();
    pick("maya");
    await flush();
    expect([...document.querySelectorAll<HTMLButtonElement>("button[data-action=resume]")].map((b) => b.dataset.id)).toEqual(["remote-1"]);
    // This Mac's answer for the same folder name comes in late.
    answerLocal([{ id: "local-1", title: "Here", lastActiveMs: 1, running: false }]);
    await flush();
    expect([...document.querySelectorAll<HTMLButtonElement>("button[data-action=resume]")].map((b) => b.dataset.id)).toEqual(["remote-1"]);
  });

  it("defers a folder picked by hand until the agent is known, then fetches once under it", async () => {
    localStorage.clear();
    let settle: (v: { agents: unknown[]; names: boolean }) => void = () => {};
    const listing = new Promise<{ agents: unknown[]; names: boolean }>((r) => { settle = r; });
    const codex = { harness: "codex", models: [], efforts: [], modes: [] };
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "list_project_dirs") return Promise.resolve(["maya"]);
      if (cmd === "list_agents") return listing;
      if (cmd === "get_config") return Promise.resolve({ agent: "codex" });
      if (cmd === "list_resumable_sessions") return Promise.resolve([]);
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    const dir = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    dir.value = "maya";
    dir.dispatchEvent(new Event("change"));
    await flush();
    expect(invoke.mock.calls.filter((c) => c[0] === "list_resumable_sessions")).toHaveLength(0);
    expect(document.querySelector(".resume__hint")?.textContent).toContain("Loading");
    settle({ agents: [{ harness: "claude-code", models: [], efforts: [], modes: [] }, codex], names: true });
    await flush();
    await flush();
    const calls = invoke.mock.calls.filter((c) => c[0] === "list_resumable_sessions");
    expect(calls).toHaveLength(1);
    expect(calls[0][1]).toEqual({ dir: "maya", machine: "", agent: "codex" });
    closeResume();
  });

  it("waits for the agent before fetching a remembered folder's sessions, then fetches them once, under that agent", async () => {
    let resolveAgents: (v: unknown) => void = () => {};
    localStorage.setItem("maya.resume.dir", "maya");
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "get_config") return Promise.resolve({ agent: "codex" });
      // list_agents settles after list_project_dirs, as it would when the backend is slower to answer.
      if (cmd === "list_agents") return new Promise((r) => (resolveAgents = r));
      if (cmd === "list_project_dirs") return Promise.resolve(["eye", "maya"]);
      if (cmd === "list_resumable_sessions") return Promise.resolve([]);
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    // The remembered folder is known, but not yet fetched: the agent isn't settled.
    expect(document.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("maya");
    expect(document.querySelector(".resume__hint")?.textContent).toContain("Loading sessions");
    expect(invoke.mock.calls.filter((c) => c[0] === "list_resumable_sessions")).toHaveLength(0);
    const claude = { harness: "claude-code" as const, models: [], efforts: [], modes: [] };
    const codex = { harness: "codex" as const, models: [], efforts: [], modes: [] };
    resolveAgents({ agents: [claude, codex], names: true });
    await flush();
    const sessionCalls = invoke.mock.calls.filter((c) => c[0] === "list_resumable_sessions");
    expect(sessionCalls).toHaveLength(1);
    expect(sessionCalls[0][1]).toEqual({ dir: "maya", machine: "", agent: "codex" });
  });

  it("opens at a given session: its machine, its project folder and agent, with its row marked", async () => {
    localStorage.setItem("maya.resume.dir", "eye");
    invoke.mockImplementation((cmd: string, args: { dir?: string; cwd?: string; machine?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([{ name: "laptop", hostname: "l", platform: "macos", connected: true }]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [{ harness: "claude-code", models: [], efforts: [], modes: [] }, { harness: "codex", models: [], efforts: [], modes: [] }], names: true });
      if (cmd === "list_project_dirs") return Promise.resolve(["eye", "maya"]);
      // The backend takes a folder name only, as project_path does.
      if (cmd === "project_folder_of") return Promise.resolve(args.cwd === "/w/maya/sub" ? "maya" : null);
      if (cmd === "list_resumable_sessions") {
        if (args.dir?.includes("/")) return Promise.reject("That folder is not in the projects directory.");
        return Promise.resolve([{ id: "other", title: "O", lastActiveMs: 1, running: false }, { id: "s9", title: "T", lastActiveMs: 1, running: false }]);
      }
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResumeAt({ machine: "laptop", cwd: "/w/maya/sub", agent: "codex", session: "s9" });
    await flush();
    expect(invoke).toHaveBeenCalledWith("project_folder_of", { cwd: "/w/maya/sub", machine: "laptop" });
    const calls = invoke.mock.calls.filter((c) => c[0] === "list_resumable_sessions");
    expect(calls.map((c) => c[1])).toEqual([{ dir: "maya", machine: "laptop", agent: "codex" }]);
    expect(document.querySelector(".modal__status--error")).toBeNull();
    expect(document.querySelector<HTMLSelectElement>("select[name=machine]")!.value).toBe("laptop");
    expect(document.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("maya");
    expect(document.querySelector<HTMLSelectElement>("select[name=agent]")!.value).toBe("codex");
    expect([...document.querySelectorAll<HTMLElement>(".resume__row--focus")].map((r) => r.dataset.id)).toEqual(["s9"]);
    closeResume();

    // A machine that is not connected (or this one, by its name) is this Mac; the remembered folder stays a folder name.
    invoke.mockClear();
    await openResumeAt({ machine: "my-mac", cwd: "/w/maya/sub", agent: "claude-code", session: "s9" });
    await flush();
    expect(invoke.mock.calls.filter((c) => c[0] === "list_resumable_sessions").map((c) => c[1])).toEqual([{ dir: "maya", machine: "", agent: "claude-code" }]);
    expect(localStorage.getItem("maya.resume.dir")).toBe("maya");
    closeResume();

    // A session outside every project folder: the dialog opens with no folder, and remembers none.
    invoke.mockClear();
    await openResumeAt({ machine: null, cwd: "/tmp/scratch", agent: "claude-code", session: "s9" });
    await flush();
    expect(invoke.mock.calls.filter((c) => c[0] === "list_resumable_sessions")).toEqual([]);
    expect(document.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("");
    expect(document.querySelector(".modal__status--error")).toBeNull();
    expect(localStorage.getItem("maya.resume.dir")).toBe("maya");
  });
});

describe("a Resume row while it waits", () => {
  it("is named by its session and shows the spinner 150 ms in, also after a repaint", async () => {
    invoke.mockReset();
    invoke.mockImplementation((cmd: string, args: { dir?: string }) => {
      if (cmd === "list_machines") return Promise.resolve([]);
      if (cmd === "get_config") return Promise.resolve({ agent: null });
      if (cmd === "list_agents") return Promise.resolve({ agents: [], names: true });
      if (cmd === "list_project_dirs") return Promise.resolve(["maya"]);
      if (cmd === "list_resumable_sessions") return Promise.resolve(args.dir === "maya" ? [{ id: "a1", title: "T", lastActiveMs: 1, running: false }] : []);
      if (cmd === "resume_session") return new Promise(() => {});
      return Promise.reject(new Error("unexpected " + cmd));
    });
    await openResume();
    await flush();
    const dir = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
    dir.value = "maya";
    dir.dispatchEvent(new Event("change"));
    await flush();
    const row = () => document.querySelector<HTMLButtonElement>("button[data-action=resume]")!;
    expect(row().getAttribute("data-pending")).toBe("resume:a1");
    vi.useFakeTimers();
    try {
      row().click();
      await vi.advanceTimersByTimeAsync(150);
      expect(row().classList.contains("is-pending")).toBe(true);
      // A repaint (the terminal pick changing, say) keeps the mark.
      const pick = document.querySelector<HTMLSelectElement>("select[name=dir]")!;
      pick.dispatchEvent(new Event("change"));
      await vi.advanceTimersByTimeAsync(0);
      expect(row().classList.contains("is-pending")).toBe(true);
    } finally {
      vi.useRealTimers();
      closeResume();
    }
  });
});

afterEach(() => resetPendingForTests());
