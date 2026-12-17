import { beforeEach, describe, expect, it, vi } from "vitest";
import css from "./mobile.css?raw";
import { makeClickGuard } from "../clickguard";
import { renderMyWork, type MyWorkDeps } from "../mywork";
import type { ActionItem, Card, DeploymentRun, ReviewPr, WorkView } from "../types";
import type { NetworkStatus } from "./network";
import { homeTab, MY_WORK_TAP, RESUME_FROM_SESSIONS, myWorkTabShown, openWorkTarget, workCounts } from "./mywork-tab";
import { renderWorkStrip, wireWorkStrip } from "./strip";

const H = 3_600_000;
const NOW = Date.parse("2026-11-30T12:00:00Z");

const item = (id: string, over: Partial<ActionItem> = {}): ActionItem => ({ id, title: `item ${id}`, createdBy: { kind: "you" }, createdAt: NOW - H, updatedAt: NOW - H, ...over });
const run = (id: number): DeploymentRun => ({
  repo: "acme/billing-api",
  runId: id,
  runNumber: id,
  workflow: "Deploy",
  branch: "main",
  sha: "abc",
  title: "Release 2.14.0",
  actor: "jane",
  url: `https://github.com/acme/billing-api/actions/runs/${id}`,
  since: new Date(NOW - 3 * H).toISOString(),
  wait: { kind: "approval", environments: [{ id: 11, name: "production" }] },
});
const view = (snap: Partial<WorkView["snapshot"]> = {}, over: Partial<WorkView> = {}): WorkView => ({
  snapshot: { actions: [], prs: [], deployments: [], recent: [], errors: [], deploymentsChecked: true, ...snap },
  mainTooOld: false,
  role: "assistant",
  canAnswerDeployments: true,
  notice: null,
  ...over,
});
const card = (sessionId: string, state: Card["state"]): Card => ({ sessionId, pid: 1, name: `card ${sessionId}`, cwd: "/w", state, stateSince: NOW - 60_000, snippet: "", awaiting: null, hasInbox: false, harness: "claude-code", pr: null, context: null });

function deps(): MyWorkDeps & { invoke: ReturnType<typeof vi.fn> } {
  return {
    invoke: vi.fn(async () => null),
    toast: vi.fn(),
    review: vi.fn(),
    openSession: vi.fn(),
    listDirs: vi.fn(async () => ["eye"]),
    cards: { guard: makeClickGuard(), act: vi.fn(), newSession: vi.fn(), resumeSession: vi.fn() },
    startFor: vi.fn(),
  };
}

/** The declarations of the first rule whose selector is exactly `selector`. */
function rule(selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const m = new RegExp(`(?:^|\\})\\s*${escaped}\\s*\\{([^}]*)\\}`, "m").exec(css);
  if (!m) throw new Error(`no rule for ${selector}`);
  return m[1]!;
}

let root: HTMLElement;
beforeEach(() => {
  document.body.innerHTML = "";
  root = document.createElement("section");
  root.id = "mywork";
  document.body.append(root);
});

const flush = () => new Promise((r) => setTimeout(r, 0));

describe("My Work on the phone", () => {
  it("phone_shows_one_column_from_the_strip", () => {
    const board = [card("s1", "awaiting"), card("s2", "completed"), card("s3", "completed"), card("s4", "idle"), card("s5", "working")];
    const v = view({ actions: [item("a"), item("b"), item("d", { closed: { how: "done", by: { kind: "you" }, at: NOW - H } })] });
    const counts = workCounts(v, board, NOW);
    expect(counts).toEqual({ todo: 2, working: 1, awaiting: 1, idle: 1, completed: 2 });

    const host = document.createElement("div");
    document.body.append(host);
    const picked = vi.fn();
    wireWorkStrip(host, picked);
    host.append(renderWorkStrip(counts, "todo"));
    const tabs = [...host.querySelectorAll<HTMLButtonElement>(".strip__tab")];
    // The desktop's order: To do, then the board's columns as Sessions has them.
    expect(tabs.map((t) => t.dataset.workColumn)).toEqual(["todo", "idle", "working", "awaiting", "completed"]);
    expect(tabs.map((t) => t.querySelector(".strip__name")?.textContent)).toEqual(["To do", "Idle", "Working", "Awaiting", "Completed"]);
    expect(tabs.map((t) => t.querySelector(".strip__count")?.textContent)).toEqual(["2", "1", "1", "1", "2"]);
    expect(tabs.map((t) => t.className)).toEqual(["strip__tab strip__tab--todo", "strip__tab strip__tab--idle", "strip__tab strip__tab--working", "strip__tab strip__tab--awaiting", "strip__tab strip__tab--completed"]);
    expect(tabs.map((t) => t.getAttribute("aria-pressed"))).toEqual(["true", "false", "false", "false", "false"]);
    tabs[4].click();
    expect(picked).toHaveBeenCalledWith("completed");

    const d = deps();
    renderMyWork(root, v, board, NOW, d, { layout: "phone", column: "todo" });
    expect([...root.querySelectorAll(".mywork > .column")].map((c) => c.className)).toEqual(["column column--todo"]);
    expect(root.querySelector(".mywork")?.classList.contains("mywork--phone")).toBe(true);
    renderMyWork(root, v, board, NOW, d, { layout: "phone", column: "completed" });
    expect([...root.querySelectorAll(".mywork > .column")].map((c) => c.className)).toEqual(["column column--completed"]);
    expect([...root.querySelectorAll<HTMLElement>(".card")].map((c) => c.dataset.sessionId).sort()).toEqual(["s2", "s3"]);
    renderMyWork(root, v, board, NOW, d, { layout: "phone", column: "idle" });
    expect([...root.querySelectorAll(".mywork > .column")].map((c) => c.className)).toEqual(["column column--idle"]);
    expect([...root.querySelectorAll<HTMLElement>(".card")].map((c) => c.dataset.sessionId)).toEqual(["s4"]);
    renderMyWork(root, v, board, NOW, d, { layout: "phone", column: "awaiting" });
    expect([...root.querySelectorAll(".mywork > .column")].map((c) => c.className)).toEqual(["column column--awaiting"]);
    expect(root.querySelectorAll(".mywork").length).toBe(1);
  });

  it("the strip's colours are To do gold, Working blue, Awaiting orange, Completed green", () => {
    expect(rule(".strip--work .strip__tab--todo")).toContain("border-bottom-color: var(--gold)");
    expect(rule(".strip--work .strip__tab--working")).toContain("border-bottom-color: var(--working)");
    expect(rule(".strip--work .strip__tab--idle")).toContain("border-bottom-color: var(--idle)");
    expect(rule(".strip--work .strip__tab--awaiting")).toContain("border-bottom-color: var(--awaiting)");
    expect(rule(".strip--work .strip__tab--completed")).toContain("border-bottom-color: var(--completed)");
  });

  it("phone_buttons_are_44px_squares_with_labels", () => {
    const linked = item("a", { source: { machine: "mac", dir: "/w", harness: "claude-code", session: "s1" } });
    renderMyWork(root, view({ actions: [linked], deployments: [run(9)] }), [card("s1", "working")], NOW, deps(), { layout: "phone" });
    const rows = [...root.querySelectorAll<HTMLElement>(".todo__row")];
    expect(rows.length).toBe(2);
    for (const r of rows) {
      // Under the text: the buttons come after the row's body, on a line of their own.
      const kids = [...r.children].map((k) => k.className.split(" ")[0]);
      expect(kids.indexOf("todo__acts")).toBeGreaterThan(kids.indexOf("todo__body"));
      for (const b of r.querySelectorAll<HTMLButtonElement>(".todo__acts button")) {
        expect(b.classList.contains("todo__btn")).toBe(true);
        expect(b.getAttribute("aria-label"), b.outerHTML).toBeTruthy();
        expect(b.querySelector("svg")).not.toBeNull();
      }
    }
    const btn = rule(".mywork--phone .todo__btn");
    expect(btn).toContain("width: 44px");
    expect(btn).toContain("height: 44px");
    expect(rule(".mywork--phone .todo__row")).toContain("flex-wrap: wrap");
    expect(rule(".mywork--phone .todo__acts")).toContain("flex-basis: 100%");
    const add = rule(".mywork--phone .todo__sessions .column__add");
    expect(add).toContain("width: 44px");
    expect(add).toContain("height: 44px");
  });

  it("a_hostile_title_is_text", () => {
    const hostile = "<img src=x onerror=alert(1)>";
    renderMyWork(root, view({ actions: [item("h", { title: hostile, createdBy: { kind: "agent", harness: "codex", label: "<b>x</b>" } })] }), [], NOW, deps(), { layout: "phone" });
    expect(root.querySelector("img")).toBeNull();
    expect(root.querySelector("b")).toBeNull();
    expect(root.querySelector(".todo__title")?.textContent).toBe(hostile);
    expect(root.querySelector(".todo__meta")?.textContent).toContain("Codex in <b>x</b>");
  });

  it("adds with a title, detail and link, and no folder", async () => {
    const d = deps();
    renderMyWork(root, view(), [], NOW, d, { layout: "phone" });
    const more = root.querySelector<HTMLButtonElement>("[data-action=todo-more]")!;
    expect(more.getAttribute("aria-label")).toBe("More: detail, link");
    more.click();
    await flush();
    expect(d.listDirs).not.toHaveBeenCalled();
    expect(root.querySelector("[name=dir]")).toBeNull();
    root.querySelector<HTMLInputElement>(".todo__input")!.value = "Rotate the token";
    root.querySelector<HTMLTextAreaElement>(".todo__more [name=detail]")!.value = "before Friday";
    root.querySelector<HTMLInputElement>(".todo__more [name=link]")!.value = "https://x.test";
    root.querySelector<HTMLButtonElement>("[data-action=todo-add]")!.click();
    await flush();
    expect(d.invoke).toHaveBeenCalledWith("work_add", { title: "Rotate the token", detail: "before Friday", link: "https://x.test" });
  });

  it("snooze on the phone sends work_due", async () => {
    const d = deps();
    renderMyWork(root, view({ actions: [item("a", { due: NOW - 1000 })] }), [], NOW, d, { layout: "phone" });
    const spy = vi.spyOn(Date, "now").mockReturnValue(NOW);
    root.querySelector<HTMLButtonElement>("[data-snooze='15m']")!.click();
    spy.mockRestore();
    await flush();
    expect(d.invoke).toHaveBeenCalledWith("work_due", { id: "a", due: NOW + 15 * 60_000 });
  });

  it("routes ▷ with rules only, and Review as before, having no brain or review prompt", () => {
    const d = deps();
    const a = item("a", { title: "Rotate the token", source: { machine: "", dir: "/w", harness: "claude-code" } });
    const older = { ...card("older", "idle"), stateSince: NOW - 2 * H };
    const newer = card("newer", "idle");
    const p: ReviewPr = { number: 1, forge: "github", repo: "acme/w", title: "pr 1", author: "omar", url: "https://github.com/acme/w/pull/1", isDraft: false, updatedAt: new Date(NOW - H).toISOString(), reasons: ["review"], myReview: null, prReview: null, prReviewers: [] };
    renderMyWork(root, view({ actions: [a], prs: [p] }), [older, newer], NOW, d, { layout: "phone" });
    root.querySelector<HTMLButtonElement>("[aria-label='Start a session for this']")!.click();
    const preset = vi.mocked(d.startFor).mock.calls[0]![0];
    expect(preset.sendTo?.picked).toBe("newer");
    expect(preset.sendTo?.check).toBeUndefined();
    root.querySelector<HTMLButtonElement>("[aria-label=Review]")!.click();
    expect(d.review).toHaveBeenCalledTimes(1);
    expect(d.startFor).toHaveBeenCalledTimes(1);
  });

  it("the desktop keeps its folder", async () => {
    const d = deps();
    renderMyWork(root, view(), [], NOW, d);
    root.querySelector<HTMLButtonElement>("[data-action=todo-more]")!.click();
    await flush();
    expect(d.listDirs).toHaveBeenCalled();
    expect(root.querySelector("[name=dir]")).not.toBeNull();
    expect(root.querySelectorAll(".mywork .column").length).toBe(5);
  });
});

describe("the phone's My Work glue", () => {
  it("opens a running session's card, and points a closed one to Resume", () => {
    const open = vi.fn();
    const toast = vi.fn();
    const live = card("s1", "working");
    openWorkTarget({ kind: "card", card: { ...live, name: "stale" } }, [live], open, toast);
    expect(open).toHaveBeenCalledWith(live);
    openWorkTarget({ kind: "history", machine: "mac", dir: "/w", harness: "claude-code", session: "old" }, [live], open, toast);
    expect(toast).toHaveBeenCalledWith(RESUME_FROM_SESSIONS);
    // The phone has no Sessions tab beside My Work: Resume sits under To do.
    expect(RESUME_FROM_SESSIONS).toBe("Resume it with Resume, under To do");
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("names the tap of an action item's notification as the hub does", () => {
    expect(MY_WORK_TAP).toBe("maya:my-work");
  });

  it("shows My Work in place of Sessions while the phone is joined to a main", () => {
    const status = (role: NetworkStatus["role"]): NetworkStatus => ({ role, code: null, assistants: [], assistant: { connected: false, mainName: "desk", error: null, mirror: null }, mainError: null });
    expect(myWorkTabShown(status("assistant"))).toBe(true);
    expect(homeTab(status("assistant"))).toBe("mywork");
    // Not joined: Sessions holds the Join card.
    expect(myWorkTabShown(status("off"))).toBe(false);
    expect(homeTab(status("off"))).toBe("sessions");
    // Joined to a main that shares no sessions: Sessions says why.
    for (const mirror of ["refused", "unsupported"] as const) {
      expect(homeTab({ ...status("assistant"), assistant: { ...status("assistant").assistant, mirror } })).toBe("sessions");
    }
  });

  it("counts nothing to do before the list comes, or from a main too old for it", () => {
    expect(workCounts(null, [card("s1", "awaiting")], NOW)).toEqual({ todo: 0, working: 0, awaiting: 1, idle: 0, completed: 0 });
    expect(workCounts(view({ actions: [item("a")] }, { mainTooOld: true }), [], NOW).todo).toBe(0);
  });
});
