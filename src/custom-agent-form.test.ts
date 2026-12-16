import { beforeEach, describe, expect, it, vi } from "vitest";
import { resetPendingForTests } from "./pending";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

import { openCustomAgentForm } from "./custom-agent-form";

const flush = () => new Promise((r) => setTimeout(r, 0));
const q = <T extends Element>(s: string) => document.querySelector<T>(s)!;

describe("custom agent form", () => {
  beforeEach(() => {
    // Close forms an earlier test left open: each holds a document listener.
    for (let i = 0; i < 10; i++) document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    document.body.innerHTML = "";
    invoke.mockReset();
    resetPendingForTests();
  });

  it("saves the trimmed command and kind", async () => {
    const saved = { agent: { id: "agent-1", command: "claude-max", kind: "claude-code" } };
    invoke.mockResolvedValue(saved);
    const done = openCustomAgentForm();
    const input = q<HTMLInputElement>("input[name=command]");
    expect(input.placeholder).toBe("claude-max");
    input.value = "  claude-max  ";
    q<HTMLButtonElement>("button[data-action=save]").click();
    expect(await done).toEqual(saved);
    expect(invoke).toHaveBeenCalledWith("save_custom_agent", { command: "claude-max", kind: "claude-code" });
    expect(document.querySelector(".customagent")).toBeNull();
  });

  it("shows the note of a save that could not add Maya's hooks, and none when there is no note", async () => {
    document.body.insertAdjacentHTML("beforeend", '<div id="toast" hidden></div>');
    const agent = { id: "agent-1", command: "claude-max", kind: "claude-code" };
    const run = async (note: string | null) => {
      invoke.mockResolvedValue({ agent, note });
      const done = openCustomAgentForm();
      q<HTMLInputElement>("input[name=command]").value = "claude-max";
      q<HTMLButtonElement>("button[data-action=save]").click();
      await done;
    };
    await run(null);
    expect(q<HTMLElement>("#toast").hidden).toBe(true);
    await run("Maya could not add her hooks to /x: denied");
    expect(q<HTMLElement>("#toast").hidden).toBe(false);
    expect(q("#toast").textContent).toBe("Maya could not add her hooks to /x: denied");
  });

  it("shows the backend's error and stays open", async () => {
    invoke.mockRejectedValue("claude-nope is not a command in your shell on this machine.");
    let result: unknown = "pending";
    void openCustomAgentForm().then((r) => (result = r));
    q<HTMLInputElement>("input[name=command]").value = "claude-nope";
    q<HTMLButtonElement>("button[data-action=save]").click();
    await flush();
    expect(q(".customagent__error").textContent).toBe("claude-nope is not a command in your shell on this machine.");
    expect(result).toBe("pending");
    q<HTMLButtonElement>("button[data-action=cancel]").click();
    await flush();
    expect(result).toBeNull();
  });

  it("cannot be closed while a save is in flight, and resolves with its result", async () => {
    const saved = { agent: { id: "agent-1", command: "claude-max", kind: "claude-code" } };
    let answer!: (v: unknown) => void;
    invoke.mockReturnValue(new Promise((r) => (answer = r)));
    let result: unknown = "pending";
    void openCustomAgentForm().then((r) => (result = r));
    q<HTMLInputElement>("input[name=command]").value = "claude-max";
    q<HTMLButtonElement>("button[data-action=save]").click();
    await flush();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    q<HTMLElement>(".modal__backdrop").click();
    q<HTMLButtonElement>(".modal__close").click();
    q<HTMLButtonElement>("button[data-action=cancel]").click();
    await flush();
    expect(result).toBe("pending");
    expect(document.querySelector(".customagent")).not.toBeNull();
    answer(saved);
    await flush();
    await flush();
    expect(result).toEqual(saved);
    expect(document.querySelector(".customagent")).toBeNull();
  });

  it("Cancel resolves null", async () => {
    const done = openCustomAgentForm();
    q<HTMLButtonElement>("button[data-action=cancel]").click();
    expect(await done).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
    expect(document.querySelector(".customagent")).toBeNull();
  });

  it("offers no OpenCode kind", () => {
    void openCustomAgentForm();
    const kinds = [...q<HTMLSelectElement>("select[name=kind]").options].map((o) => o.value);
    expect(kinds).toEqual(["claude-code", "codex", "grok", "kiro", "antigravity"]);
    expect(document.body.textContent).not.toMatch(/OpenCode/);
  });

  it("does not save an empty command", () => {
    void openCustomAgentForm();
    q<HTMLButtonElement>("button[data-action=save]").click();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("keeps Escape to itself", async () => {
    const under = vi.fn();
    document.addEventListener("keydown", under);
    const done = openCustomAgentForm();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    expect(await done).toBeNull();
    expect(under).not.toHaveBeenCalled();
    document.removeEventListener("keydown", under);
  });

  it("gives focus back to what had it", async () => {
    const opener = document.createElement("button");
    document.body.append(opener);
    opener.focus();
    const done = openCustomAgentForm();
    expect(document.activeElement).not.toBe(opener);
    q<HTMLButtonElement>("button[data-action=cancel]").click();
    await done;
    expect(document.activeElement).toBe(opener);
  });

  it("asks for the command in the backend's words", () => {
    void openCustomAgentForm();
    q<HTMLButtonElement>("button[data-action=save]").click();
    expect(q(".customagent__error").textContent).toBe("Type the command that starts the agent.");
  });
});
