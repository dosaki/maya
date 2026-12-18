import { beforeEach, describe, expect, it, vi } from "vitest";
import { resetPendingForTests } from "./pending";
import { AGENT_NOTE, HERSELF_NOTE, INSTRUCTIONS_PLACEHOLDER, UNATTENDED_NOTE, openRoutineForm } from "./routine-form";
import { toInputValue } from "./due";
import type { AgentInfo } from "./newsession";
import type { Routine } from "./types";

const flush = () => new Promise((r) => setTimeout(r, 0));
const q = <T extends Element>(s: string) => document.querySelector<T>(s)!;
const agents: AgentInfo[] = [
  { harness: "claude-code", models: [{ id: "opus", label: "Opus", efforts: [] }], efforts: [], modes: [] },
  { harness: "codex", models: [{ id: "gpt", label: "GPT", efforts: [] }], efforts: [], modes: [] },
  { harness: "grok", models: [], efforts: [], modes: [] },
];
const invoke = vi.fn();
const onDone = vi.fn();
const open = (r: Routine | null = null, machine = "", herself = false) => openRoutineForm(document.body, r, { invoke, agents, custom: [{ id: "c1", command: "claude-max", kind: "claude-code" }], machine, herself, onDone });
const set = (s: string, v: string) => {
  const e = q<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>(s);
  e.value = v;
  e.dispatchEvent(new Event("change"));
};
const save = () => q<HTMLButtonElement>("button[data-action=save]").click();
const saved = () => invoke.mock.calls.find((c) => c[0] === "routine_save")![1].routine as Routine;

describe("routine form", () => {
  beforeEach(() => {
    for (let i = 0; i < 5; i++) document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    document.body.innerHTML = "";
    invoke.mockReset();
    invoke.mockResolvedValue({});
    onDone.mockReset();
    resetPendingForTests();
  });

  it("the form says which machine runs the routine", () => {
    open(null, "Mac");
    expect(document.querySelector(".routineform__machine")?.textContent).toBe("Runs on Mac");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    document.body.innerHTML = "";
    open();
    expect(document.querySelector(".routineform__machine")?.textContent).toBe("Runs on this machine");
  });

  it("offers_maya_herself_where_her_brain_runs", async () => {
    const texts = () => [...document.querySelectorAll<HTMLOptionElement>("select[name=agent] option")].map((o) => o.textContent);
    open();
    expect(texts()).not.toContain("Maya (herself)");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    document.body.innerHTML = "";
    open(null, "", true);
    const t = texts();
    expect(t.indexOf("Maya (herself)")).toBe(t.length - 1);
    const hidden = () => ["select[name=model]", "input[name=folder]", "input[name=limit]"].map((s) => q(s).closest("label")!.hidden);
    expect(hidden()).toEqual([false, false, false]);
    set("input[name=name]", "Review");
    set("textarea[name=instructions]", "start my review sessions");
    set("select[name=agent]", "herself");
    expect(hidden()).toEqual([true, true, true]);
    const notes = [...document.querySelectorAll<HTMLElement>(".routineform__note")];
    expect(notes.find((n) => n.textContent === HERSELF_NOTE)!.hidden).toBe(false);
    expect(notes.find((n) => n.textContent === AGENT_NOTE)!.hidden).toBe(true);
    expect(notes.find((n) => n.textContent === UNATTENDED_NOTE)!.hidden).toBe(true);
    save();
    await flush();
    expect(saved()).toMatchObject({ herself: true, agent: "other" });
  });

  it("editing a herself routine selects Maya (herself), even where her brain does not run", () => {
    const r = { id: "r1", name: "Review", instructions: "x", agent: "other", herself: true, schedule: { kind: "manual" }, limitMin: 30, enabled: true, createdAt: 1 } as Routine;
    open(r);
    const sel = q<HTMLSelectElement>("select[name=agent]");
    expect(sel.options[sel.selectedIndex].textContent).toBe("Maya (herself)");
  });

  it("a new routine saves every field", async () => {
    open();
    expect(q<HTMLTextAreaElement>("textarea[name=instructions]").placeholder).toBe(INSTRUCTIONS_PLACEHOLDER);
    set("input[name=name]", "  Inbox  ");
    set("textarea[name=instructions]", "/inbox-watch");
    set("select[name=model]", "opus");
    set("input[name=folder]", " /tmp/x ");
    set("input[name=limit]", "45");
    q<HTMLInputElement>("input[name=enabled]").checked = false;
    set("input[name=every-n]", "2");
    set("select[name=every-unit]", "h");
    save();
    await flush();
    expect(saved()).toEqual({ id: "", createdAt: 0, name: "Inbox", instructions: "/inbox-watch", agent: "claude-code", custom: null, model: "opus", folder: "/tmp/x", schedule: { kind: "every", minutes: 120, days: 0 }, limitMin: 45, enabled: false });
    expect(onDone).toHaveBeenCalled();
    expect(document.querySelector(".routineform")).toBeNull();
  });

  it("each schedule kind saves its shape", async () => {
    // Saves fail here, so the form stays open for the next kind.
    invoke.mockRejectedValue("no");
    open();
    set("input[name=name]", "R");
    set("select[name=schedule]", "every");
    set("input[name=every-n]", "15");
    set("select[name=every-unit]", "min");
    q<HTMLInputElement>("input[name=window-on]").click();
    set("input[name=window-from]", "09:30");
    set("input[name=window-to]", "17:00");
    q<HTMLButtonElement>("button[data-day='0']").click();
    q<HTMLButtonElement>("button[data-day='6']").click();
    save();
    await flush();
    expect(saved().schedule).toEqual({ kind: "every", minutes: 15, window: { from: 570, to: 1020 }, days: 65 });

    invoke.mockClear();
    set("select[name=schedule]", "at");
    set("input[name=at-time]", "08:00");
    q<HTMLButtonElement>("button[data-action=add-time]").click();
    document.querySelectorAll<HTMLInputElement>("input[name=at-time]")[1].value = "18:15";
    save();
    await flush();
    expect(saved().schedule).toEqual({ kind: "at", times: [480, 1095], days: 65 });

    invoke.mockClear();
    const when = new Date(2027, 0, 5, 7, 30).getTime();
    set("select[name=schedule]", "once");
    set("input[name=once-at]", toInputValue(when));
    save();
    await flush();
    expect(saved().schedule).toEqual({ kind: "once", at: when });

    invoke.mockClear();
    set("select[name=schedule]", "manual");
    save();
    await flush();
    expect(saved().schedule).toEqual({ kind: "manual" });
  });

  it("editing fills the form from the routine", async () => {
    const r: Routine = { id: "r1", name: "Nightly", instructions: "do it", agent: "codex", custom: null, model: "gpt", folder: "/work", schedule: { kind: "every", minutes: 180, window: { from: 60, to: 120 }, days: 3 }, limitMin: 10, enabled: false, createdAt: 99 };
    open(r);
    expect(q<HTMLInputElement>("input[name=name]").value).toBe("Nightly");
    expect(q<HTMLSelectElement>("select[name=agent]").value).toBe("codex");
    expect(q<HTMLSelectElement>("select[name=model]").value).toBe("gpt");
    expect(q<HTMLInputElement>("input[name=every-n]").value).toBe("3");
    expect(q<HTMLSelectElement>("select[name=every-unit]").value).toBe("h");
    expect(q<HTMLInputElement>("input[name=window-from]").value).toBe("01:00");
    expect(q<HTMLButtonElement>("button[data-day='1']").getAttribute("aria-pressed")).toBe("true");
    expect(q<HTMLButtonElement>("button[data-day='2']").getAttribute("aria-pressed")).toBe("false");
    save();
    await flush();
    expect(saved()).toEqual(r);
  });

  it("agents that can't reach Maya on their own get the note", () => {
    open();
    const note = () => [...document.querySelectorAll<HTMLElement>(".routineform__note")].find((n) => n.textContent === AGENT_NOTE)!;
    expect(note().hidden).toBe(true);
    set("select[name=agent]", "grok");
    expect(note().hidden).toBe(false);
    set("select[name=agent]", "codex");
    expect(note().hidden).toBe(true);
    expect([...document.querySelectorAll(".routineform__note")].some((n) => n.textContent === UNATTENDED_NOTE)).toBe(true);
  });

  it("a custom agent is saved with its id and kind", async () => {
    open();
    set("input[name=name]", "R");
    set("select[name=agent]", "custom:c1");
    save();
    await flush();
    expect(saved().agent).toBe("claude-code");
    expect(saved().custom).toBe("c1");
  });

  it("a save error stays in the form", async () => {
    invoke.mockRejectedValue("Give the routine a name.");
    open();
    save();
    await flush();
    expect(q(".routineform__error").textContent).toBe("Give the routine a name.");
    expect((q(".routineform__error") as HTMLElement).hidden).toBe(false);
    expect(document.querySelector(".routineform")).not.toBeNull();
    expect(onDone).not.toHaveBeenCalled();
  });

  it("delete needs a second click", async () => {
    open({ id: "r1", name: "N", instructions: "x", agent: "claude-code", schedule: { kind: "manual" }, limitMin: 30, enabled: true, createdAt: 1 });
    const del = q<HTMLButtonElement>("button[data-action=delete]");
    del.click();
    await flush();
    expect(invoke).not.toHaveBeenCalled();
    expect(del.textContent).toBe("Delete — click again");
    del.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_delete", { id: "r1" });
    expect(onDone).toHaveBeenCalled();
    expect(document.querySelector(".routineform")).toBeNull();
  });

  it("Escape closes the form", () => {
    open();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(document.querySelector(".routineform")).toBeNull();
  });

  it("a click beside the form closes it only when nothing was changed", () => {
    const backdrop = () => q<HTMLElement>(".routineform .modal__backdrop").click();
    open();
    backdrop();
    expect(document.querySelector(".routineform")).toBeNull();

    open();
    set("textarea[name=instructions]", "Check my mail");
    backdrop();
    expect(document.querySelector(".routineform")).not.toBeNull();
    q<HTMLButtonElement>("button[data-action=cancel]").click();
    expect(document.querySelector(".routineform")).toBeNull();

    // A day picked, or a time added, is a change too.
    open();
    q<HTMLButtonElement>("button[data-day='2']").click();
    backdrop();
    expect(document.querySelector(".routineform")).not.toBeNull();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(document.querySelector(".routineform")).toBeNull();
    open();
    q<HTMLButtonElement>("button[data-action=add-time]").click();
    backdrop();
    expect(document.querySelector(".routineform")).not.toBeNull();
  });
});
