import { describe, expect, it, vi } from "vitest";
import { setLocalMachine } from "./machines";
import { comboLabel, defaultKeys, setKeyBindings } from "./keys";
import { CLAUDE_AGENT, folderFor, optionFields, presetMachine, renderNewSession, type AgentInfo, type NewSessionModel } from "./newsession";
import styles from "./styles.css?raw";
import type { Card } from "./types";

const handlers = () => ({ onStart: vi.fn(), onClose: vi.fn(), onOpenSettings: vi.fn(), onMachine: vi.fn(), onAgent: vi.fn(), onModel: vi.fn() });
const base: NewSessionModel = {
  dirs: ["a", "sonarqube"],
  dir: null,
  prompt: "",
  status: null,
  busy: false,
  needsSetup: false,
  options: {},
  machines: [{ name: "This Mac", value: "" }],
  machine: "",
  agents: [CLAUDE_AGENT],
  agent: "claude-code",
  names: true,
  worktrees: true,
  worktree: false,
  agentsLoaded: true,
  name: "",
  terminals: null,
  terminal: null,
};
const twoMachines = [{ name: "This Mac", value: "" }, { name: "laptop", value: "laptop" }];
const defaults = { agent: "claude-code", name: "", model: "", effort: "", mode: "", worktree: false };

const mac = { platform: "macos", choices: ["terminal", "iterm", "native"] as ("terminal" | "iterm" | "native")[], default: "terminal" as const };

describe("renderNewSession", () => {
  it("offers a Terminal pick between Agent and Directory only when the machine lists terminals", () => {
    const agents = [CLAUDE_AGENT, { ...CLAUDE_AGENT, harness: "codex" as const }];
    const withPick = renderNewSession({ ...base, agents, terminals: mac }, handlers());
    const names = [...withPick.querySelectorAll("select")].map((s) => s.name);
    expect(names.slice(0, 3)).toEqual(["agent", "terminal", "dir"]);
    expect(renderNewSession({ ...base, agents, terminals: null }, handlers()).querySelector("select[name=terminal]")).toBeNull();
  });

  it("starts with the picked terminal, or the default when it is left alone", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, prompt: "go", terminals: mac }, h);
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenLastCalledWith("", null, "go", { ...defaults, terminal: "terminal" });
    el.querySelector<HTMLSelectElement>("select[name=terminal]")!.value = "iterm";
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenLastCalledWith("", null, "go", { ...defaults, terminal: "iterm" });
  });

  it("keeps Start disabled until the machine's agents are listed", () => {
    const h = handlers();
    const waiting = renderNewSession({ ...base, prompt: "fix the build", agentsLoaded: false }, h);
    const start = waiting.querySelector<HTMLButtonElement>("button[data-action=start]")!;
    expect(start.disabled).toBe(true);
    start.click();
    expect(h.onStart).not.toHaveBeenCalled();
    const ready = renderNewSession({ ...base, prompt: "fix the build" }, h);
    expect(ready.querySelector<HTMLButtonElement>("button[data-action=start]")!.disabled).toBe(false);
  });

  it("lists Let Maya choose first, then the folders", () => {
    const el = renderNewSession(base, handlers());
    const opts = [...el.querySelectorAll<HTMLOptionElement>("select[name=dir] option")];
    expect(opts.map((o) => o.textContent)).toEqual(["Let Maya choose", "a", "sonarqube", "Other folder…"]);
    expect(opts[0].value).toBe("");
  });

  it("ends the folders with Other folder…, which shows a path box and its hint only while chosen", () => {
    const el = renderNewSession(base, handlers());
    const select = el.querySelector<HTMLSelectElement>("select[name=dir]")!;
    expect(select.options[select.options.length - 1].textContent).toBe("Other folder…");
    expect(el.querySelector("input[name=dirPath]")).toBeNull();
    expect(el.querySelector(".newsession__hint")).toBeNull();
    select.selectedIndex = select.options.length - 1;
    select.dispatchEvent(new Event("change"));
    expect(el.querySelector("input[name=dirPath]")).not.toBeNull();
    expect(el.querySelector(".newsession__hint")?.textContent).toBe("A full path, starting with / or ~.");
    select.value = "a";
    select.dispatchEvent(new Event("change"));
    expect(el.querySelector("input[name=dirPath]")).toBeNull();
    expect(el.querySelector(".newsession__hint")).toBeNull();
  });

  it("with Other folder… starts in the typed path, and only once there is one", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, prompt: "go", otherDir: true, typedDir: "" }, h);
    const start = el.querySelector<HTMLButtonElement>("button[data-action=start]")!;
    const path = el.querySelector<HTMLInputElement>("input[name=dirPath]")!;
    expect(start.disabled).toBe(true);
    path.value = "  ~/work/api  ";
    path.dispatchEvent(new Event("input"));
    expect(start.disabled).toBe(false);
    path.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onStart).toHaveBeenCalledWith("", "~/work/api", "go", defaults);
  });

  it("shows a remembered path when Other folder… is chosen again", () => {
    const el = renderNewSession({ ...base, typedDir: "/srv/app" }, handlers());
    const select = el.querySelector<HTMLSelectElement>("select[name=dir]")!;
    expect(select.value).toBe("");
    select.selectedIndex = select.options.length - 1;
    select.dispatchEvent(new Event("change"));
    expect(el.querySelector<HTMLInputElement>("input[name=dirPath]")!.value).toBe("/srv/app");
  });

  it("on a remote machine takes a typed path over there, saying so", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, machines: twoMachines, machine: "laptop", prompt: "go", otherDir: true, typedDir: "~/api" }, h);
    const select = el.querySelector<HTMLSelectElement>("select[name=dir]")!;
    expect(select.options[select.selectedIndex].textContent).toBe("Other folder…");
    expect([...el.querySelectorAll(".newsession__hint")].map((p) => p.textContent)).toContain("A full path on laptop, starting with / or ~.");
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenCalledWith("laptop", "~/api", "go", defaults);
  });

  it("starts only with a non-blank prompt, passing the machine, selected folder or null", () => {
    const h = handlers();
    const el = renderNewSession(base, h);
    const start = el.querySelector<HTMLButtonElement>("button[data-action=start]")!;
    const ta = el.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    expect(start.disabled).toBe(true);
    ta.value = "  fix ci  ";
    ta.dispatchEvent(new Event("input"));
    expect(start.disabled).toBe(false);
    start.click();
    expect(h.onStart).toHaveBeenCalledWith("", null, "fix ci", defaults);
    el.querySelector<HTMLSelectElement>("select[name=dir]")!.value = "sonarqube";
    ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onStart).toHaveBeenLastCalledWith("", "sonarqube", "fix ci", defaults);
  });

  it("starts and adds lines with the keys chosen in Settings, and names the start key in the hint", () => {
    setKeyBindings({ send: ["Ctrl+Enter"], newLine: ["Enter"] });
    try {
      const h = handlers();
      const el = renderNewSession({ ...base, prompt: "fix" }, h);
      const ta = el.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
      expect(ta.placeholder).toContain(`(${comboLabel("Ctrl+Enter")} to start)`);
      ta.setSelectionRange(3, 3);
      ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      expect(h.onStart).not.toHaveBeenCalled();
      expect(ta.value).toBe("fix\n");
      ta.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true, cancelable: true }));
      expect(h.onStart).toHaveBeenCalledWith("", null, "fix", defaults);
    } finally {
      setKeyBindings(defaultKeys());
    }
  });

  it("offers model, effort and mode with Default first and passes the choices to start", () => {
    const h = handlers();
    const el = renderNewSession(base, h);
    const texts = (name: string) => [...el.querySelectorAll<HTMLOptionElement>(`select[name=${name}] option`)].map((o) => o.textContent);
    expect(texts("model")).toEqual(["Default", "Fable", "Opus", "Sonnet", "Haiku"]);
    expect(texts("effort")).toEqual(["Default", "low", "medium", "high", "xhigh", "max"]);
    expect(texts("mode")).toEqual(["Default", "manual", "acceptEdits", "plan", "auto", "dontAsk", "bypassPermissions"]);
    for (const name of ["model", "effort", "mode"]) expect(el.querySelector<HTMLSelectElement>(`select[name=${name}]`)!.value).toBe("");
    el.querySelector<HTMLSelectElement>("select[name=model]")!.value = "opus";
    el.querySelector<HTMLSelectElement>("select[name=effort]")!.value = "high";
    el.querySelector<HTMLSelectElement>("select[name=mode]")!.value = "plan";
    const ta = el.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "go";
    ta.dispatchEvent(new Event("input"));
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenCalledWith("", null, "go", { agent: "claude-code", name: "", model: "opus", effort: "high", mode: "plan", worktree: false });
  });

  it("preselects the remembered options", () => {
    const el = renderNewSession({ ...base, options: { model: "sonnet", effort: "max", mode: "acceptEdits" } }, handlers());
    expect(el.querySelector<HTMLSelectElement>("select[name=model]")!.value).toBe("sonnet");
    expect(el.querySelector<HTMLSelectElement>("select[name=effort]")!.value).toBe("max");
    expect(el.querySelector<HTMLSelectElement>("select[name=mode]")!.value).toBe("acceptEdits");
  });

  it("disables Start while busy and ignores clicks, showing the status", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, prompt: "go", busy: true, status: { ok: true, text: "Choosing a repository…" } }, h);
    const start = el.querySelector<HTMLButtonElement>("button[data-action=start]")!;
    expect(start.disabled).toBe(true);
    start.click();
    expect(h.onStart).not.toHaveBeenCalled();
    expect(el.querySelector(".modal__status")?.textContent).toBe("Choosing a repository…");
  });

  it("shows the setup hint with an Open Settings button when no projects directory is set", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, needsSetup: true }, h);
    expect(el.querySelector("textarea")).toBeNull();
    expect(el.querySelector(".modal__setup")?.textContent).toContain("projects directory");
    el.querySelector<HTMLButtonElement>("button[data-action=open-settings]")!.click();
    expect(h.onOpenSettings).toHaveBeenCalled();
  });

  it("closes on backdrop and the close button", () => {
    const h = handlers();
    const el = renderNewSession(base, h);
    el.querySelector<HTMLElement>(".modal__backdrop")!.click();
    el.querySelector<HTMLButtonElement>("button[data-action=close]")!.click();
    expect(h.onClose).toHaveBeenCalledTimes(2);
  });

  it("renders no Machine picker with a single machine", () => {
    const el = renderNewSession(base, handlers());
    expect(el.querySelector("select[name=machine]")).toBeNull();
  });

  it("offers a Machine picker before the folder select when more than one machine is known", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, machines: twoMachines, machine: "" }, h);
    const sel = el.querySelector<HTMLSelectElement>("select[name=machine]")!;
    expect([...sel.options].map((o) => [o.value, o.textContent])).toEqual([["", "This Mac"], ["laptop", "laptop"]]);
    expect(sel.value).toBe("");
    const fields = [...el.querySelectorAll(".newsession__field")];
    expect(fields[0].querySelector("select[name=machine]")).not.toBeNull();
    expect(fields[1].querySelector("select[name=dir]")).not.toBeNull();
    sel.value = "laptop";
    sel.dispatchEvent(new Event("change"));
    expect(h.onMachine).toHaveBeenCalledWith("laptop");
  });

  it("passes the selected machine to onStart", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, machines: twoMachines, machine: "laptop" }, h);
    const ta = el.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")!;
    ta.value = "go";
    ta.dispatchEvent(new Event("input"));
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenCalledWith("laptop", "a", "go", defaults);
  });

  it("on a remote machine picks the first folder, and Start stays disabled without one", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, machines: twoMachines, machine: "laptop", prompt: "go" }, h);
    expect(el.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("a");
    expect(el.querySelector<HTMLButtonElement>("button[data-action=start]")!.disabled).toBe(false);
    // Its folders have not arrived yet: nothing to pick, nothing to start.
    const empty = renderNewSession({ ...base, dirs: [], machines: twoMachines, machine: "laptop", prompt: "go" }, h);
    expect(empty.querySelector<HTMLSelectElement>("select[name=dir]")!.value).toBe("");
    const start = empty.querySelector<HTMLButtonElement>("button[data-action=start]")!;
    expect(start.disabled).toBe(true);
    start.click();
    expect(h.onStart).not.toHaveBeenCalled();
  });

  it("disables Let Maya choose with a hint when a remote machine is selected", () => {
    const el = renderNewSession({ ...base, machines: twoMachines, machine: "laptop" }, handlers());
    const auto = el.querySelector<HTMLOptionElement>("select[name=dir] option[value='']")!;
    expect(auto.disabled).toBe(true);
    expect(el.querySelector(".newsession__hint")?.textContent).toContain("choose");
    const local = renderNewSession({ ...base, machines: twoMachines, machine: "" }, handlers());
    expect(local.querySelector<HTMLOptionElement>("select[name=dir] option[value='']")!.disabled).toBe(false);
    expect(local.querySelector(".newsession__hint")).toBeNull();
  });

  it("without a local machine shows the lone assistant, and asks to pair when there is none", () => {
    setLocalMachine(false);
    try {
      const one = renderNewSession({ ...base, machines: [{ name: "laptop", value: "laptop" }], machine: "laptop" }, handlers());
      expect([...one.querySelectorAll<HTMLOptionElement>("select[name=machine] option")].map((o) => o.textContent)).toEqual(["laptop"]);
      const h = handlers();
      const none = renderNewSession({ ...base, machines: [], machine: "", noMachines: true }, h);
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

const CODEX: AgentInfo = {
  harness: "codex",
  models: [
    { id: "gpt-6.1-sol", label: "GPT-6.1-Sol", efforts: ["low", "medium", "high", "xhigh", "max", "ultra"] },
    { id: "gpt-5.5", label: "GPT-5.5", efforts: ["low", "medium", "high", "xhigh"] },
  ],
  efforts: ["low", "medium", "high", "xhigh"],
  modes: ["read-only", "workspace-write", "danger-full-access"],
};
const GROK: AgentInfo = { harness: "grok", models: [{ id: "grok-4.7", label: "grok-4.7", efforts: [] }], efforts: [], modes: ["default", "plan"] };

describe("agents", () => {
  it("hides the Agent field when Claude Code is the only agent", () => {
    expect(renderNewSession(base, handlers()).querySelector("select[name=agent]")).toBeNull();
  });

  it("lists the installed agents and reports a change", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, agents: [CLAUDE_AGENT, CODEX, GROK] }, h);
    const sel = el.querySelector<HTMLSelectElement>("select[name=agent]")!;
    expect([...sel.options].map((o) => o.textContent)).toEqual(["Claude Code", "Codex", "Grok Build"]);
    sel.value = "codex";
    sel.dispatchEvent(new Event("change"));
    expect(h.onAgent).toHaveBeenCalledWith("codex");
  });

  it("shows only the fields the agent has", () => {
    const el = renderNewSession({ ...base, agents: [CLAUDE_AGENT, GROK], agent: "grok" }, handlers());
    expect(el.querySelector("select[name=effort]")).toBeNull();
    expect([...el.querySelector<HTMLSelectElement>("select[name=mode]")!.options].map((o) => o.value)).toEqual(["", "default", "plan"]);
  });

  it("offers the chosen Codex model's efforts, and the common ones for Default", () => {
    expect(optionFields(CODEX, "gpt-6.1-sol").find((f) => f.name === "effort")!.choices.map(([v]) => v)).toContain("ultra");
    expect(optionFields(CODEX, "").find((f) => f.name === "effort")!.choices.map(([v]) => v)).toEqual(["low", "medium", "high", "xhigh"]);
  });

  it("a_remembered_model_no_longer_listed_falls_back_to_default", () => {
    const el = renderNewSession({ ...base, agents: [CLAUDE_AGENT, CODEX], agent: "codex", options: { model: "gpt-4", effort: "", mode: "" } }, handlers());
    expect(el.querySelector<HTMLSelectElement>("select[name=model]")!.value).toBe("");
  });

  it("starts with the agent and the name", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, agents: [CLAUDE_AGENT, CODEX], agent: "codex", dir: "a", prompt: "go" }, h);
    el.querySelector<HTMLInputElement>("input[name=name]")!.value = "  Fix CI ";
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenCalledWith("", "a", "go", { agent: "codex", name: "Fix CI", model: "", effort: "", mode: "", worktree: false });
  });

  it("starts from the Name field with the send shortcut", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, dir: "a", prompt: "go" }, h);
    const name = el.querySelector<HTMLInputElement>("input[name=name]")!;
    name.value = "Fix CI";
    name.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(h.onStart).toHaveBeenCalledWith("", "a", "go", { ...defaults, name: "Fix CI" });
  });

  it("an_older_remote_offers_claude_only_and_no_name", () => {
    const el = renderNewSession({ ...base, machines: twoMachines, machine: "laptop", names: false }, handlers());
    expect(el.querySelector("input[name=name]")).toBeNull();
    expect(el.querySelector("select[name=agent]")).toBeNull();
  });

  it("offers New worktree, off by default, and passes it to start", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, prompt: "go" }, h);
    const box = el.querySelector<HTMLInputElement>("label.newsession__check input[type=checkbox][name=worktree]")!;
    expect(box.checked).toBe(false);
    expect(box.closest("label")!.textContent).toBe("New worktree");
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenLastCalledWith("", null, "go", defaults);
    box.checked = true;
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenLastCalledWith("", null, "go", { ...defaults, worktree: true });
  });

  it("warns that a worktree session cannot be resumed from the list while it is ticked", () => {
    const el = renderNewSession(base, handlers());
    const box = el.querySelector<HTMLInputElement>("input[name=worktree]")!;
    expect(el.querySelector(".newsession__warning")).toBeNull();
    box.checked = true;
    box.dispatchEvent(new Event("change"));
    expect(el.querySelector(".newsession__warning")!.textContent).toBe(
      "Once this session is closed, Maya cannot resume it from the Resume list. Resume it from its folder with the agent.",
    );
    box.checked = false;
    box.dispatchEvent(new Event("change"));
    expect(el.querySelector(".newsession__warning")).toBeNull();
  });

  it("lays the New worktree box and its text on one line, in the theme's colours", () => {
    expect(styles).toContain(".newsession__check { display: flex; align-self: flex-start; align-items: center; gap: 8px; color: var(--text); cursor: pointer; }");
    expect(styles).toContain(".newsession__check input { margin: 0; }");
  });

  it("shows the warning at once when the box comes back ticked", () => {
    const el = renderNewSession({ ...base, worktree: true }, handlers());
    expect(el.querySelector<HTMLInputElement>("input[name=worktree]")!.checked).toBe(true);
    expect(el.querySelector(".newsession__warning")).not.toBeNull();
  });

  it("hides New worktree for a machine that cannot start one", () => {
    const h = handlers();
    const el = renderNewSession({ ...base, worktrees: false, worktree: true, prompt: "go" }, h);
    expect(el.querySelector("input[name=worktree]")).toBeNull();
    el.querySelector<HTMLButtonElement>("button[data-action=start]")!.click();
    expect(h.onStart).toHaveBeenCalledWith("", null, "go", defaults);
  });
});

describe("a preset's machine and folder", () => {
  it("folderFor takes the last segment of the path that is an offered folder", () => {
    expect(folderFor("/Users/me/dev/maya", ["maya", "web"])).toBe("maya");
    expect(folderFor("/Users/me/dev/maya/.worktrees/fix", ["maya", "fix-other"])).toBe("maya");
    expect(folderFor("C:\\Users\\me\\dev\\maya", ["maya"])).toBe("maya");
    expect(folderFor("/Users/me/dev", ["maya"])).toBeNull();
    expect(folderFor("", ["maya"])).toBeNull();
  });

  it("presetMachine names an offered machine only", () => {
    const choices = [{ name: "This Mac", value: "" }, { name: "Laptop", value: "Laptop" }];
    expect(presetMachine("Laptop", choices)).toBe("Laptop");
    expect(presetMachine("Gone", choices)).toBeNull();
    expect(presetMachine(null, choices)).toBeNull();
    expect(presetMachine("", choices)).toBeNull();
  });
});

describe("Send to", () => {
  const card = (sessionId: string, over: Partial<Card>): Card =>
    ({ sessionId, pid: 1, name: "c", cwd: "/d/maya", state: "idle", stateSince: 0, snippet: "", awaiting: null, hasInbox: false, harness: "claude-code", pr: null, context: null, ...over }) as Card;

  it("sets session names as text and shows a busy session's hint under the field", () => {
    const busy = card("s1", { name: "<b>busy</b>", state: "working" });
    const sendTo = { sessions: [busy], picked: "s1", newLabel: "New session" };
    const h = { ...handlers(), onSend: vi.fn() };
    const el = renderNewSession({ ...base, prompt: "go", sendTo, sendTarget: "s1" }, h);
    const opt = el.querySelector<HTMLOptionElement>("select[name=sendTo] option")!;
    expect(opt.textContent).toBe("<b>busy</b> · working");
    expect(opt.querySelector("b")).toBeNull();
    expect(el.querySelector(".newsession__hint")?.textContent).toBe("Gets this when it finishes its current step");
    el.querySelector<HTMLButtonElement>(".newsession__actions button")!.click();
    expect(h.onSend).toHaveBeenCalledWith("s1", "go");
    expect(h.onStart).not.toHaveBeenCalled();
  });

  it("New review session renders only Send to and Start, which calls onNew", () => {
    const sendTo = { sessions: [card("s1", { name: "maya-fix" })], picked: null, newLabel: "New review session", onNew: vi.fn() };
    const h = { ...handlers(), onNew: vi.fn() };
    const el = renderNewSession({ ...base, prompt: "", agentsLoaded: false, sendTo, sendTarget: null }, h);
    expect([...el.querySelectorAll("select, input, textarea")].map((n) => n.getAttribute("name"))).toEqual(["sendTo"]);
    const start = el.querySelector<HTMLButtonElement>(".newsession__actions button")!;
    expect(start.textContent).toBe("Start");
    start.click();
    expect(h.onNew).toHaveBeenCalledTimes(1);
    expect(h.onStart).not.toHaveBeenCalled();
  });

  it("without Send to renders no Send to field", () => {
    expect(renderNewSession(base, handlers()).querySelector("select[name=sendTo]")).toBeNull();
  });
});
