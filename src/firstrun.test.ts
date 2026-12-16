import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

import { maybeShowFirstRun, needsFirstRun, renderFirstRun } from "./firstrun";

const flush = () => new Promise((r) => setTimeout(r, 0));
const claude = { harness: "claude-code" as const, models: [], efforts: [], modes: [] };
const codex = { harness: "codex" as const, models: [], efforts: [], modes: [] };
const handlers = () => ({ onChoose: vi.fn(), onCustom: vi.fn(), onContinue: vi.fn(), onSkip: vi.fn() });

describe("renderFirstRun", () => {
  it("lists the installed agents with the first preselected, and continues", () => {
    const h = handlers();
    const el = renderFirstRun({ agents: [claude, codex], chosen: "claude-code", saving: false, error: null }, h);
    expect(el.querySelector("h2")?.textContent).toBe("Which agent should power Maya?");
    const radios = el.querySelectorAll<HTMLInputElement>("input[name=agent]");
    expect([...radios].map((r) => r.value)).toEqual(["claude-code", "codex", "new-custom"]);
    expect(radios[0].checked).toBe(true);
    radios[1].click();
    expect(h.onChoose).toHaveBeenCalledWith("codex");
    el.querySelector<HTMLButtonElement>("button[data-action=continue]")!.click();
    expect(h.onContinue).toHaveBeenCalled();
    expect(el.querySelector(".modal__backdrop")).not.toBeNull();
    expect(el.querySelector("button[data-action=close]")).toBeNull();
    expect(el.querySelector("button[data-action=skip]")).toBeNull();
  });

  it("says when nothing is installed and falls back to Claude Code", () => {
    const el = renderFirstRun({ agents: [], chosen: "claude-code", saving: false, error: null }, handlers());
    expect(el.textContent).toContain("Claude Code, Codex, Antigravity, Grok Build, Kiro CLI or OpenCode");
    expect(el.querySelector("button[data-action=continue]")?.textContent).toBe("Continue with Claude Code");
    expect(renderFirstRun({ agents: null, chosen: "claude-code", saving: false, error: null }, handlers()).textContent).toContain("Looking for agents");
  });

  it("offers Custom… and this machine's custom agents when nothing is installed", () => {
    const h = handlers();
    const mine = { id: "c9", command: "claude-max", kind: "claude-code" as const };
    const el = renderFirstRun({ agents: [], chosen: "claude-code", customAgents: [mine], saving: false, error: null }, h);
    const radios = el.querySelectorAll<HTMLInputElement>("input[name=agent]");
    expect([...radios].map((r) => r.value)).toEqual(["custom:c9", "new-custom"]);
    el.querySelector<HTMLInputElement>("input[value=new-custom]")!.click();
    expect(h.onCustom).toHaveBeenCalled();
    expect(el.querySelector("button[data-action=continue]")?.textContent).toBe("Continue with Claude Code");
    radios[0].click();
    expect(h.onChoose).toHaveBeenCalledWith("claude-code", "c9");
    expect(el.querySelector("button[data-action=continue]")?.textContent).toBe("Continue");
    const picked = renderFirstRun({ agents: [], chosen: "claude-code", custom: "c9", customAgents: [mine], saving: false, error: null }, h);
    expect(picked.querySelector<HTMLInputElement>("input[value='custom:c9']")!.checked).toBe(true);
    expect(picked.querySelector("button[data-action=continue]")?.textContent).toBe("Continue");
  });
});

describe("maybeShowFirstRun", () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="modal-host"></div>';
    invoke.mockReset();
  });

  it("does nothing when an agent is chosen", async () => {
    expect(needsFirstRun({ agent: "codex" })).toBe(false);
    expect(needsFirstRun({})).toBe(true);
    invoke.mockImplementation((cmd: string) => (cmd === "get_config" ? Promise.resolve({ agent: "codex" }) : Promise.reject(new Error(cmd))));
    await maybeShowFirstRun();
    expect(document.querySelector(".modal")).toBeNull();
  });

  it("asks once, saves the choice with a cleared model for a non-Claude agent, and closes", async () => {
    let config: Record<string, unknown> = { completedTimeoutMinutes: 30, agentModel: "sonnet" };
    invoke.mockImplementation((cmd: string, args?: { config?: Record<string, unknown> }) => {
      if (cmd === "get_config") return Promise.resolve({ ...config });
      if (cmd === "list_agents") return Promise.resolve({ agents: [claude, codex], names: true });
      if (cmd === "set_config") {
        config = { ...args!.config };
        return Promise.resolve({ ...config });
      }
      return Promise.reject(new Error("unexpected " + cmd));
    });
    const changed = vi.fn();
    window.addEventListener("maya:config-changed", changed);
    const shown = maybeShowFirstRun();
    await flush();
    expect(document.querySelector("h2")?.textContent).toBe("Which agent should power Maya?");
    await flush();
    document.querySelector<HTMLInputElement>("input[name=agent][value=codex]")!.click();
    document.querySelector<HTMLButtonElement>("button[data-action=continue]")!.click();
    await flush();
    await flush();
    await shown;
    expect(invoke).toHaveBeenCalledWith("set_config", { config: expect.objectContaining({ agent: "codex", agentModel: "" }) });
    expect(document.querySelector(".modal")).toBeNull();
    // Settings, if already showing, rereads the config.
    expect(changed).toHaveBeenCalledTimes(1);
    window.removeEventListener("maya:config-changed", changed);
  });

  it("offers Skip for now when the save is refused, which closes without saving", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "get_config") return Promise.resolve({ completedTimeoutMinutes: 30, projectsDir: "/gone" });
      if (cmd === "list_agents") return Promise.resolve({ agents: [claude, codex], names: true });
      if (cmd === "set_config") return Promise.reject("projects folder does not exist: /gone");
      return Promise.reject(new Error("unexpected " + cmd));
    });
    let done = false;
    const shown = maybeShowFirstRun().then(() => {
      done = true;
    });
    await flush();
    await flush();
    expect(document.querySelector("button[data-action=skip]")).toBeNull();
    document.querySelector<HTMLButtonElement>("button[data-action=continue]")!.click();
    await flush();
    await flush();
    expect(document.querySelector(".modal__status--error")?.textContent).toContain("projects folder does not exist");
    const skip = document.querySelector<HTMLButtonElement>("button[data-action=skip]")!;
    expect(skip.textContent).toBe("Skip for now");
    expect(done).toBe(false);
    skip.click();
    await shown;
    expect(document.querySelector(".modal")).toBeNull();
    expect(invoke.mock.calls.filter((c) => c[0] === "set_config")).toHaveLength(1);
  });

  it("Custom… saves the new agent as the brain", async () => {
    let config: Record<string, unknown> = { completedTimeoutMinutes: 30 };
    const saved = { id: "c9", command: "claude-max", kind: "claude-code" };
    invoke.mockImplementation((cmd: string, args?: { config?: Record<string, unknown>; command?: string }) => {
      if (cmd === "get_config") return Promise.resolve({ ...config });
      if (cmd === "list_agents") return Promise.resolve({ agents: [claude, codex], names: true, custom: [] });
      if (cmd === "save_custom_agent") {
        config = { ...config, customAgents: [saved] };
        return Promise.resolve({ agent: { ...saved, command: args!.command } });
      }
      if (cmd === "set_config") {
        config = { ...args!.config };
        return Promise.resolve({ ...config });
      }
      return Promise.reject(new Error("unexpected " + cmd));
    });
    const shown = maybeShowFirstRun();
    await flush();
    await flush();
    document.querySelector<HTMLInputElement>("input[name=agent][value=new-custom]")!.click();
    await flush();
    const form = document.querySelector(".customagent")!;
    expect(form).not.toBeNull();
    form.querySelector<HTMLInputElement>("input[name=command]")!.value = "claude-max";
    form.querySelector<HTMLButtonElement>("button[data-action=save]")!.click();
    await flush();
    await flush();
    expect(document.querySelector(".customagent")).toBeNull();
    const radio = document.querySelector<HTMLInputElement>("input[name=agent][value='custom:c9']")!;
    expect(radio.checked).toBe(true);
    expect(radio.closest("label")!.textContent).toBe("claude-max · Claude Code");
    document.querySelector<HTMLButtonElement>("button[data-action=continue]")!.click();
    await flush();
    await flush();
    await shown;
    expect(config).toEqual(expect.objectContaining({ agent: "claude-code", agentCustom: "c9", customAgents: [saved] }));
  });

  it("a cancelled Custom… goes back to the agent chosen before", async () => {
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "get_config") return Promise.resolve({ completedTimeoutMinutes: 30 });
      if (cmd === "list_agents") return Promise.resolve({ agents: [claude, codex], names: true, custom: [] });
      if (cmd === "set_config") return Promise.resolve({});
      return Promise.reject(new Error("unexpected " + cmd));
    });
    const shown = maybeShowFirstRun();
    await flush();
    await flush();
    document.querySelector<HTMLInputElement>("input[name=agent][value=codex]")!.click();
    document.querySelector<HTMLInputElement>("input[name=agent][value=new-custom]")!.click();
    await flush();
    document.querySelector<HTMLButtonElement>(".customagent button[data-action=cancel]")!.click();
    await flush();
    expect(document.querySelector<HTMLInputElement>("input[name=agent][value=codex]")!.checked).toBe(true);
    document.querySelector<HTMLButtonElement>("button[data-action=continue]")!.click();
    await flush();
    await flush();
    await shown;
    const write = invoke.mock.calls.find(([cmd]) => cmd === "set_config")![1] as { config: Record<string, unknown> };
    expect(write.config.agent).toBe("codex");
    expect("agentCustom" in write.config).toBe(false);
  });
});
