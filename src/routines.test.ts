import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderRoutines, waitingCount, type RoutinesDeps } from "./routines";
import type { MachineRoutines, Routine, RoutineQuestion, RoutineRow, RoutinesView, RunRecord } from "./types";

const NOW = new Date(2026, 11, 17, 12, 0, 0).getTime();
const MIN = 60_000;
const at = (d: number, h: number, m: number) => new Date(2026, 11, d, h, m, 0).getTime();
const hhmm = (ms: number) => `${String(new Date(ms).getHours()).padStart(2, "0")}:${String(new Date(ms).getMinutes()).padStart(2, "0")}`;

const routine = (id: string, over: Partial<Routine> = {}): Routine => ({
  id,
  name: `Routine ${id}`,
  instructions: "do it",
  agent: "claude-code",
  schedule: { kind: "every", minutes: 15, window: { from: 480, to: 1140 }, days: 31 },
  limitMin: 30,
  enabled: true,
  createdAt: NOW - 1000,
  ...over,
});
const record = (id: string, over: Partial<RunRecord> = {}): RunRecord => ({
  id,
  routine: "r1",
  started: NOW - 10 * MIN,
  ended: NOW - 9 * MIN,
  outcome: "done",
  summary: "All clear",
  costUsd: 0.04,
  late: false,
  trigger: "schedule",
  notes: [],
  ...over,
});
const row = (r: Routine, over: Partial<RoutineRow> = {}): RoutineRow => ({ routine: r, scheduleText: "Every 15 min, 08:00-19:00 on weekdays", next: at(17, 12, 15), last: null, running: null, failures: 0, reachesMaya: false, ...over });
const question = (id: string, over: Partial<RoutineQuestion> = {}): RoutineQuestion => ({ id, routine: "r1", run: "run-1", question: "Deploy now?", options: ["Yes", "No"], at: NOW - MIN, ...over });
const view = (rows: RoutineRow[], waiting: RoutineQuestion[] = [], scheduler = true): RoutinesView => ({ routines: rows, waiting, scheduler });

let root: HTMLElement;
let invoke: ReturnType<typeof vi.fn>;
let openForm: ReturnType<typeof vi.fn>;
const deps = (over: Partial<RoutinesDeps> = {}): RoutinesDeps => ({ invoke: invoke as RoutinesDeps["invoke"], openForm: openForm as RoutinesDeps["openForm"], toast: () => {}, ...over });
const flush = () => new Promise((r) => setTimeout(r, 0));
const btn = (label: string) => [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label)!;

beforeEach(() => {
  document.body.innerHTML = '<section id="routines"></section>';
  root = document.getElementById("routines")!;
  invoke = vi.fn(async () => undefined);
  openForm = vi.fn();
});

describe("renderRoutines", () => {
  it("shows the empty state and a New routine button", () => {
    renderRoutines(root, view([]), NOW, deps());
    expect(root.textContent).toContain("No routines yet. A routine runs an agent on a schedule on this machine.");
    btn("New routine").click();
    expect(openForm).toHaveBeenCalledWith(null);
  });

  it("says when another Maya on this machine runs the routines", () => {
    renderRoutines(root, view([row(routine("r1"))]), NOW, deps());
    expect(root.textContent).not.toContain("Another Maya");
    renderRoutines(root, view([row(routine("r1"))], [], false), NOW, deps());
    expect(root.querySelector(".routines__elsewhere")?.textContent).toBe("Another Maya on this machine runs these routines.");
    expect(root.textContent).toContain("Routine r1");
  });

  it("lists waiting questions first, with their options", () => {
    renderRoutines(root, view([row(routine("r1"))], [question("q1")]), NOW, deps());
    const first = root.querySelector(".routines__section")!;
    expect(first.textContent).toContain("Waiting for you (1)");
    expect(first.textContent).toContain("Routine r1");
    expect(first.textContent).toContain("Deploy now?");
    expect([...first.querySelectorAll("button")].map((b) => b.textContent)).toEqual(expect.arrayContaining(["Yes", "No", "Send", "Dismiss"]));
    expect(first.querySelector("button")!.getAttribute("data-pending")).toBe("routine-answer:/q1");
  });

  it("answering sends routine_answer with the option, or the typed reply, and Dismiss drops the question", async () => {
    renderRoutines(root, view([row(routine("r1"))], [question("q1")]), NOW, deps());
    btn("No").click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_answer", { id: "q1", answer: "No" });
    root.querySelector<HTMLInputElement>("input.routines__reply")!.value = "later today";
    btn("Send").click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_answer", { id: "q1", answer: "later today" });
    btn("Dismiss").click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_dismiss", { id: "q1" });
  });

  it("a_herself_routine_reads_maya_herself", () => {
    renderRoutines(root, view([row(routine("r1", { agent: "other", herself: true }))]), NOW, deps());
    expect(root.querySelector(".routines__agent")?.textContent).toBe("Maya (herself)");
  });

  it("a row shows agent, schedule, last outcome and next run", () => {
    const r = routine("r1", { model: "opus" });
    renderRoutines(root, view([row(r, { last: record("a"), next: at(17, 12, 15) }), row(routine("r2", { agent: "codex", enabled: false }), { next: at(18, 9, 0) })]), NOW, deps());
    const rows = root.querySelectorAll(".routines__row");
    expect(rows[0].textContent).toContain("Routine r1");
    expect(rows[0].textContent).toContain("Claude Code · opus");
    expect(rows[0].textContent).toContain("Every 15 min, 08:00-19:00 on weekdays");
    expect(rows[0].textContent).toContain("✓");
    expect(rows[0].textContent).toContain("10m ago");
    expect(rows[0].textContent).toContain("All clear");
    expect(rows[0].textContent).toContain(`next ${hhmm(at(17, 12, 15))}`);
    expect(rows[0].textContent).toContain("●");
    expect(rows[1].textContent).toContain("◌");
    expect(rows[1].textContent).toContain("Codex");
    expect(rows[1].textContent).toMatch(/next \w{3} 09:00/);
  });

  it("names a custom agent by its label and each outcome by its mark", () => {
    const custom = [{ id: "c1", command: "claude-max", kind: "claude-code" as const }];
    const outcomes: [RunRecord["outcome"], string][] = [["failed", "✗"], ["timedOut", "⏱"], ["stopped", "■"], ["skipped", "↷"]];
    renderRoutines(root, view([row(routine("r1", { custom: "c1" }), { last: record("a", { outcome: "failed", summary: null, error: "boom" }) }), ...outcomes.map(([o], i) => row(routine(`o${i}`), { last: record(`b${i}`, { outcome: o }) }))]), NOW, deps({ customAgents: () => custom }));
    const rows = root.querySelectorAll(".routines__row");
    expect(rows[0].textContent).toContain("claude-max · Claude Code");
    expect(rows[0].textContent).toContain("boom");
    outcomes.forEach(([, mark], i) => expect(rows[i + 1].textContent).toContain(mark));
  });

  it("a running routine shows its timer and Stop", () => {
    renderRoutines(root, view([row(routine("r1"), { running: { run: "run-9", started: NOW - 72_000 } })]), NOW, deps());
    const r = root.querySelector(".routines__row")!;
    expect(r.textContent).toContain("⟳ running 1m 12s");
    expect(r.textContent).toContain("Stop");
    expect(r.textContent).not.toContain("Run now");
  });

  it("Run now, Pause and Stop send their commands with per-row pending names", async () => {
    renderRoutines(root, view([row(routine("r1")), row(routine("r2"), { running: { run: "x", started: NOW } })]), NOW, deps());
    expect(btn("Run now").getAttribute("data-pending")).toBe("routine-run:/r1");
    expect(btn("Pause").getAttribute("data-pending")).toBe("routine-pause:/r1");
    expect(btn("Stop").getAttribute("data-pending")).toBe("routine-stop:/r2");
    btn("Run now").click();
    btn("Pause").click();
    btn("Stop").click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_run_now", { id: "r1" });
    expect(invoke).toHaveBeenCalledWith("routine_set_enabled", { id: "r1", enabled: false });
    expect(invoke).toHaveBeenCalledWith("routine_stop", { id: "r2" });
  });

  it("Resume re-enables a paused routine and Edit opens the form with it", async () => {
    const paused = routine("r1", { enabled: false });
    renderRoutines(root, view([row(paused)]), NOW, deps());
    btn("Resume").click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_set_enabled", { id: "r1", enabled: true });
    btn("Edit").click();
    expect(openForm).toHaveBeenCalledWith(paused);
  });

  it("History lists runs and opens a run's log", async () => {
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "routine_history") return [record("a", { notes: ["checked 3 repos"], costUsd: 0.04 }), record("b", { outcome: "failed", error: "no agent", summary: null })];
      if (cmd === "routine_log") return "line one\nline two";
      return undefined;
    });
    renderRoutines(root, view([row(routine("r1"))]), NOW, deps());
    btn("History").click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_history", { id: "r1" });
    const hist = root.querySelector(".routines__history")!;
    expect(hist.querySelectorAll(".routines__run").length).toBe(2);
    expect(hist.textContent).toContain("$0.04");
    expect(hist.textContent).toContain("checked 3 repos");
    expect(hist.textContent).toContain("no agent");
    hist.querySelector<HTMLElement>(".routines__run")!.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_log", { id: "r1", run: "a" });
    expect(root.querySelector("pre.routines__log")!.textContent).toBe("line one\nline two");
    btn("History").click();
    expect(root.querySelector(".routines__history")).toBeNull();
  });

  it("repaints keep the same nodes (morph)", () => {
    renderRoutines(root, view([row(routine("r1"))], [question("q1")]), NOW, deps());
    const before = root.querySelector(".routines__row");
    const q = root.querySelector(".routines__question");
    renderRoutines(root, view([row(routine("r1"), { last: record("a") })], [question("q1")]), NOW + 1000, deps());
    expect(root.querySelector(".routines__row")).toBe(before);
    expect(root.querySelector(".routines__question")).toBe(q);
    expect(root.querySelectorAll(".routines__row").length).toBe(1);
  });

  const laptop = (over: Partial<MachineRoutines> = {}): MachineRoutines => ({ machine: "laptop", routines: [row(routine("routine-1", { name: "Laptop one" }))], waiting: [], scheduler: true, ...over });
  const withOthers = (others: MachineRoutines[], rows = [row(routine("routine-1", { name: "Mac one" }))], waiting: RoutineQuestion[] = []): RoutinesView => ({ ...view(rows, waiting), machine: "Mac", others });
  const sectionOf = (name: string) => [...root.querySelectorAll<HTMLElement>(".routines__section")].find((s) => s.querySelector(".routines__heading")?.textContent?.startsWith(name))!;

  it("same_ids_on_two_machines_stay_apart", async () => {
    invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => (cmd === "routine_on" && (args?.op as { op: string }).op === "history" ? [record("a", { routine: "routine-1" })] : undefined));
    renderRoutines(root, withOthers([laptop()]), NOW, deps());
    const lap = sectionOf("laptop");
    const runLaptop = [...lap.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Run now")!;
    expect(runLaptop.getAttribute("data-pending")).toBe("routine-run:laptop/routine-1");
    runLaptop.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_on", { machine: "laptop", op: { op: "runNow", id: "routine-1" } });
    expect(invoke).not.toHaveBeenCalledWith("routine_run_now", expect.anything());
    [...sectionOf("laptop").querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "History")!.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_on", { machine: "laptop", op: { op: "history", id: "routine-1" } });
    expect(sectionOf("laptop").querySelector(".routines__history")).not.toBeNull();
    expect(sectionOf("This machine").querySelector(".routines__history")).toBeNull();
    [...sectionOf("This machine").querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Run now")!.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_run_now", { id: "routine-1" });
  });

  it("an_away_machine_is_greyed_and_its_buttons_disabled", async () => {
    renderRoutines(root, withOthers([laptop({ away: true, waiting: [question("q9", { routine: "routine-1" })] })]), NOW, deps());
    const lap = sectionOf("laptop");
    expect(lap.classList.contains("routines__away")).toBe(true);
    expect(lap.textContent).toContain("laptop is away");
    const buttons = [...lap.querySelectorAll<HTMLButtonElement>("button")];
    expect(buttons.length).toBeGreaterThan(0);
    expect(buttons.every((b) => b.disabled)).toBe(true);
    buttons.forEach((b) => b.click());
    await flush();
    expect(invoke).not.toHaveBeenCalled();
    expect([...root.querySelectorAll<HTMLButtonElement>(".routines__waiting button")].every((b) => b.disabled)).toBe(true);
  });

  it("other_machines_offer_no_edit_and_their_questions_answer_through_routine_on", async () => {
    const v = withOthers([laptop({ waiting: [question("q7", { routine: "routine-1" })] })], [row(routine("routine-1"))], [question("q1", { routine: "routine-1" })]);
    renderRoutines(root, v, NOW, deps());
    expect(sectionOf("laptop").querySelector("[data-act=edit]")).toBeNull();
    expect(sectionOf("This machine").querySelector("[data-act=edit]")).not.toBeNull();
    expect(root.querySelector(".routines__waiting .routines__heading")!.textContent).toBe("Waiting for you (2)");
    expect(waitingCount(v)).toBe(2);
    const card = [...root.querySelectorAll(".routines__question")].find((c) => c.textContent?.includes("laptop"))!;
    expect(card.textContent).toContain("Laptop one · laptop");
    [...card.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Yes")!.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_on", { machine: "laptop", op: { op: "answer", id: "q7", answer: "Yes" } });
    [...card.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Dismiss")!.click();
    await flush();
    expect(invoke).toHaveBeenCalledWith("routine_on", { machine: "laptop", op: { op: "dismiss", id: "q7" } });
  });

  it("a_phone_view_has_no_section_of_its_own_and_no_new_routine", () => {
    renderRoutines(root, { ...withOthers([laptop()], []), phone: true }, NOW, deps());
    expect(root.textContent).not.toContain("This machine");
    expect(root.querySelector("[data-act=new]")).toBeNull();
    expect(root.textContent).toContain("Laptop one");
  });

  it("a_desktop_assistant_sees_other_machines_questions_without_answer_controls", async () => {
    const v: RoutinesView = { ...withOthers([laptop({ waiting: [question("q7", { routine: "routine-1" })] })], [row(routine("routine-1"))], [question("q1", { routine: "routine-1" })]), answersOthers: false };
    renderRoutines(root, v, NOW, deps());
    const card = [...root.querySelectorAll<HTMLElement>(".routines__question")].find((c) => c.textContent?.includes("laptop"))!;
    expect(card.textContent).toContain("Deploy now?");
    expect(card.querySelectorAll("button").length).toBe(0);
    expect(card.querySelector("input")).toBeNull();
    expect(card.textContent).toContain("Answer this on the main Maya, on laptop, or on the phone.");
    expect(waitingCount(v)).toBe(1);
    expect(root.querySelector(".routines__waiting .routines__heading")!.textContent).toBe("Waiting for you (1)");
    const own = [...root.querySelectorAll<HTMLElement>(".routines__question")].find((c) => !c.textContent?.includes("laptop"))!;
    expect([...own.querySelectorAll("button")].map((b) => b.textContent)).toEqual(expect.arrayContaining(["Yes", "No", "Send", "Dismiss"]));
    expect(own.textContent).not.toContain("Answer this on the main Maya");
    expect(waitingCount({ ...v, answersOthers: true })).toBe(2);
  });

  it("a_log_header_is_not_clickable_on_other_machines_a_desktop_assistant_cannot_read_or_away_ones", async () => {
    invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => (cmd === "routine_on" && (args?.op as { op: string }).op === "history" ? [record("a", { routine: "routine-1" })] : undefined));
    renderRoutines(root, withOthers([laptop()]), NOW, deps());
    [...sectionOf("laptop").querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "History")!.click();
    await flush();
    expect(sectionOf("laptop").querySelectorAll("[data-act=log]").length).toBe(1);
    renderRoutines(root, { ...withOthers([laptop()]), answersOthers: false }, NOW, deps());
    expect(sectionOf("laptop").querySelectorAll("[data-act=log]").length).toBe(0);
    expect(sectionOf("laptop").textContent).toContain("All clear");
    expect(sectionOf("This machine").querySelector("[data-act=log]")).toBeNull();
  });

  it("an_away_machines_log_header_is_not_clickable", async () => {
    invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => (cmd === "routine_on" && (args?.op as { op: string }).op === "history" ? [record("a", { routine: "routine-1" })] : undefined));
    renderRoutines(root, withOthers([laptop()]), NOW, deps());
    [...sectionOf("laptop").querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "History")!.click();
    await flush();
    renderRoutines(root, withOthers([laptop({ away: true })]), NOW, deps());
    expect(sectionOf("laptop").querySelector(".routines__history")).not.toBeNull();
    expect(sectionOf("laptop").querySelector("[data-act=log]")).toBeNull();
  });

  it("the_phone_says_so_when_no_machine_has_routines", () => {
    renderRoutines(root, { ...withOthers([], []), phone: true }, NOW, deps());
    expect(root.textContent).toContain("No routines on any machine yet.");
    renderRoutines(root, { ...withOthers([laptop()], []), phone: true }, NOW, deps());
    expect(root.textContent).not.toContain("No routines on any machine yet.");
  });
});
