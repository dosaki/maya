import { describe, expect, it, vi } from "vitest";
import { approvalCount, deploymentActionFor, dismissRun, moveRun, renderDeployments, withoutRun, type RowUi } from "./deployments";
import type { DeployBlocker, DeploymentRun, DeploymentState } from "./types";

const NOW = Date.parse("2026-09-29T10:00:00Z");

const run = (runId: number, wait: DeploymentRun["wait"]): DeploymentRun => ({
  repo: "O/r",
  runId,
  runNumber: 40 + runId,
  workflow: "Deploy",
  branch: "main",
  sha: "0123456789abcdef",
  title: `change ${runId}`,
  actor: "jane",
  url: `https://github.com/O/r/actions/runs/${runId}`,
  since: "2026-09-29T08:00:00Z",
  wait,
});
const approval = (runId: number, envs: string[]) => run(runId, { kind: "approval", environments: envs.map((name, id) => ({ id, name })) });
const blocked = (runId: number, by: DeployBlocker | null) => run(runId, { kind: "blocked", by });
const state = (runs: DeploymentRun[], over: Partial<DeploymentState> = {}): DeploymentState => ({
  runs,
  error: null,
  off: false,
  assistant: false,
  fetchedAt: 1,
  dismissed: [],
  ...over,
});
const ui = (busy: number[] = [], errors: [number, string][] = [], showDismissed = false): RowUi => ({ busy: new Set(busy), errors: new Map(errors), showDismissed });

describe("renderDeployments", () => {
  it("paints an approval row with its environments and both buttons", () => {
    const root = renderDeployments(state([approval(7, ["production"])]), NOW, ui());
    expect(root.querySelector(".pr__chip")?.textContent).toBe("production");
    expect([...root.querySelectorAll("button[data-action=reject], button[data-action=approve]")].map((b) => b.textContent)).toEqual(["Reject", "Approve"]);
    const row = root.querySelector<HTMLElement>("[data-run-id='7']")!;
    expect(row.dataset.repo).toBe("O/r");
    expect(row.querySelector(".pr__meta")?.textContent).toBe("jane · waiting 2h");
    expect([...row.children].map((c) => c.className)).toEqual(["pr__main", "card__actions"]);
    const right = [...row.querySelector(":scope > .card__actions")!.children].map((c) => (c as HTMLElement).dataset.action ?? c.className);
    expect(right).toEqual(["pr__chip", "dismiss", "reject", "approve"]);
    expect(row.querySelector("[data-action=dismiss]")?.textContent).toBe("Dismiss");
    expect(row.querySelector("[data-action=open-run]")?.textContent).toBe("Deploy");
    expect(row.querySelector(".pr__title")?.textContent).toBe("change 7");
  });

  it("paints a blocked row with what it waits on and no buttons", () => {
    const root = renderDeployments(state([approval(7, ["production"]), blocked(9, { runId: 7, sha: "a1b2c3d4e5", title: "fix login redirect", url: "u" })]), NOW, ui());
    const row = root.querySelector<HTMLElement>("[data-run-id='9']")!;
    expect(row.classList.contains("deploy--blocked")).toBe(true);
    expect(row.querySelector("[data-action=open-blocker]")?.textContent).toBe("Waiting on a1b2c3d fix login redirect");
    expect(row.querySelector("[data-action=approve]")).toBeNull();
    expect(row.querySelector("[data-action=reject]")).toBeNull();
    expect(row.querySelector("[data-action=dismiss]")).toBeNull();
    expect(row.querySelector(".pr__chip")).toBeNull();
    expect(row.querySelector(":scope > .pr__main [data-action=open-blocker]")).not.toBeNull();
    expect(deploymentActionFor(row.querySelector("[data-action=open-blocker]")!)).toEqual({ kind: "open-blocker", repo: "O/r", runId: 9 });
  });

  it("says waiting on another deployment when the blocker is unknown", () => {
    const root = renderDeployments(state([blocked(9, null)]), NOW, ui());
    const row = root.querySelector<HTMLElement>("[data-run-id='9']")!;
    expect(row.textContent).toContain("Waiting on another deployment");
    expect(row.querySelector("[data-action=open-blocker]")).toBeNull();
  });

  it("disables a busy row's buttons and shows its error", () => {
    const root = renderDeployments(state([approval(7, ["production"]), approval(8, ["production"])]), NOW, ui([7], [[7, "403: nope"]]));
    const mine = root.querySelector<HTMLElement>("[data-run-id='7']")!;
    expect(mine.querySelector<HTMLButtonElement>("[data-action=approve]")!.disabled).toBe(true);
    expect(mine.querySelector<HTMLButtonElement>("[data-action=reject]")!.disabled).toBe(true);
    expect(mine.querySelector<HTMLButtonElement>("[data-action=dismiss]")!.disabled).toBe(true);
    expect(mine.querySelector(".deploy__error")?.textContent).toBe("403: nope");
    const other = root.querySelector<HTMLElement>("[data-run-id='8']")!;
    expect(other.querySelector<HTMLButtonElement>("[data-action=approve]")!.disabled).toBe(false);
    expect(other.querySelector(".deploy__error")).toBeNull();
  });

  it("hides the dismissed rows behind a line that counts them", () => {
    const root = renderDeployments(state([approval(7, ["production"])], { dismissed: [approval(8, ["production"]), approval(9, ["eu"])] }), NOW, ui());
    expect(root.querySelector("[data-run-id='8']")).toBeNull();
    expect(root.querySelector(".deploy__dismissed")?.textContent).toBe("2 dismissed · Show");
    expect(root.lastElementChild?.classList.contains("deploy__dismissed")).toBe(true);
    expect(deploymentActionFor(root.querySelector("[data-action=toggle-dismissed]")!)).toEqual({ kind: "toggle-dismissed" });
  });

  it("shows the dismissed rows, greyed, with only Undismiss, once asked", () => {
    const root = renderDeployments(state([], { dismissed: [approval(8, ["production"])] }), NOW, ui([], [[8, "could not save"]], true));
    expect(root.querySelector(".reviews__empty")?.textContent).toBe("No deployments are waiting on you.");
    expect(root.querySelector(".deploy__dismissed")?.textContent).toBe("1 dismissed · Hide");
    const row = root.querySelector<HTMLElement>("[data-run-id='8']")!;
    expect(row.classList.contains("deploy--dismissed")).toBe(true);
    expect(row.querySelector("[data-action=approve]")).toBeNull();
    expect(row.querySelector("[data-action=reject]")).toBeNull();
    expect(row.querySelector("[data-action=dismiss]")).toBeNull();
    expect(row.querySelector(".pr__chip")?.textContent).toBe("production");
    expect(row.querySelector(".deploy__error")?.textContent).toBe("could not save");
    expect(deploymentActionFor(row.querySelector("[data-action=undismiss]")!)).toEqual({ kind: "undismiss", repo: "O/r", runId: 8 });
    expect(deploymentActionFor(row.querySelector("[data-action=open-run]")!)).toEqual({ kind: "open-run", repo: "O/r", runId: 8 });
  });

  it("has no dismissed line when nothing is dismissed", () => {
    expect(renderDeployments(state([approval(7, ["p"])]), NOW, ui([], [], true)).querySelector(".deploy__dismissed")).toBeNull();
  });

  it("shows the empty, checking, off and assistant states", () => {
    expect(renderDeployments(state([]), NOW, ui()).textContent).toBe("No deployments are waiting on you.");
    expect(renderDeployments(state([], { fetchedAt: null }), NOW, ui()).textContent).toBe("Checking…");
    const off = renderDeployments(state([], { off: true }), NOW, ui());
    expect(off.textContent).toBe("GitHub is off. Turn it on in Settings → Git. Open Settings");
    expect(off.querySelector("button[data-action=git-settings]")?.textContent).toBe("Open Settings");
    expect(renderDeployments(state([], { assistant: true, off: true }), NOW, ui()).textContent).toBe("Deployments are checked on the main.");
    const err = renderDeployments(state([approval(7, ["p"])], { error: "rate limited" }), NOW, ui());
    expect(err.querySelector(".reviews__error")?.textContent).toBe("rate limited");
    expect(err.firstElementChild?.classList.contains("reviews__error")).toBe(true);
  });
});

describe("deploymentActionFor", () => {
  it("reads a click into an action", () => {
    const root = renderDeployments(state([approval(7, ["production"]), blocked(9, { runId: 7, sha: "a1b2c3d4e5", title: "t", url: "u" })]), NOW, ui());
    const pick = (sel: string) => root.querySelector<HTMLElement>(sel)!;
    expect(deploymentActionFor(pick("[data-run-id='7'] [data-action=approve]"))).toEqual({ kind: "approve", repo: "O/r", runId: 7, environmentIds: [0] });
    expect(deploymentActionFor(pick("[data-run-id='7'] [data-action=reject]"))).toEqual({ kind: "reject", repo: "O/r", runId: 7, environmentIds: [0] });
    expect(deploymentActionFor(pick("[data-run-id='7'] [data-action=dismiss]"))).toEqual({ kind: "dismiss", repo: "O/r", runId: 7 });
    expect(deploymentActionFor(pick("[data-run-id='7'] [data-action=open-run]"))).toEqual({ kind: "open-run", repo: "O/r", runId: 7 });
    expect(deploymentActionFor(pick("[data-run-id='9'] [data-action=open-blocker]"))).toEqual({ kind: "open-blocker", repo: "O/r", runId: 9 });
    expect(deploymentActionFor(pick("[data-run-id='7'] .pr__title"))).toBeNull();
    const off = renderDeployments(state([], { off: true }), NOW, ui());
    expect(deploymentActionFor(off.querySelector("button")!)).toEqual({ kind: "git-settings" });
  });
});

describe("deploymentActionFor environments", () => {
  it("carries the ids of the environments the row displayed", () => {
    const root = renderDeployments(state([approval(7, ["production", "eu", "us"])]), NOW, ui());
    const approve = root.querySelector<HTMLElement>("[data-run-id='7'] [data-action=approve]")!;
    expect(deploymentActionFor(approve)).toEqual({ kind: "approve", repo: "O/r", runId: 7, environmentIds: [0, 1, 2] });
  });
});

describe("approvalCount", () => {
  it("counts only approval rows", () => {
    expect(approvalCount([approval(7, ["p"]), blocked(9, null)])).toBe(1);
  });
});

describe("withoutRun", () => {
  it("drops only the run with that repo and id", () => {
    const other = { ...approval(7, ["p"]), repo: "O/other" };
    const s = state([approval(7, ["p"]), other, blocked(9, null)], { error: "e" });
    const next = withoutRun(s, "O/r", 7);
    expect(next.runs.map((r) => `${r.repo}#${r.runId}`)).toEqual(["O/other#7", "O/r#9"]);
    expect(next.error).toBe("e");
    expect(s.runs).toHaveLength(3);
  });
});

describe("pending names and moveRun", () => {
  it("names every row button after its run", () => {
    const root = renderDeployments(
      state([approval(7, ["production"]), blocked(8, { sha: "abcdef1234", title: "t", url: "u" } as DeployBlocker)], { dismissed: [approval(9, ["x"])] }),
      NOW,
      ui([], [], true),
    );
    const names = [...root.querySelectorAll("[data-pending]")].map((b) => b.getAttribute("data-pending"));
    expect(names).toEqual(expect.arrayContaining(["deploy-open:7", "deploy-approve:7", "deploy-reject:7", "deploy-dismiss:7", "deploy-open:8", "deploy-blocker:8", "deploy-undismiss:9"]));
  });

  it("moves a run to dismissed and back, and leaves an unknown run alone", () => {
    const s = state([approval(1, ["a"]), approval(2, ["a"])]);
    const d = moveRun(s, "O/r", 1, true);
    expect(d.runs.map((r) => r.runId)).toEqual([2]);
    expect(d.dismissed.map((r) => r.runId)).toEqual([1]);
    const back = moveRun(d, "O/r", 1, false);
    expect(back.runs.map((r) => r.runId).sort()).toEqual([1, 2]);
    expect(back.dismissed).toEqual([]);
    expect(moveRun(s, "O/r", 99, true)).toBe(s);
    expect(moveRun(s, "other/r", 1, true)).toBe(s);
  });
});

describe("dismissRun", () => {
  const setup = (invoke: (c: string, a: { repo: string; runId: number }) => Promise<unknown>) => {
    let st = state([approval(1, ["a"])]);
    const u = ui();
    const seen: number[] = [];
    const toast = vi.fn();
    const deps = { invoke, getState: () => st, setState: (s: DeploymentState) => (st = s), paint: () => seen.push(st.dismissed.length), toast, ui: u };
    return { deps, get: () => st, u, seen, toast };
  };

  it("has the row dismissed before invoke resolves", async () => {
    let release!: () => void;
    const t = setup(() => new Promise<void>((r) => (release = r)));
    const p = dismissRun({ kind: "dismiss", repo: "O/r", runId: 1 }, t.deps);
    expect(t.get().dismissed.map((r) => r.runId)).toEqual([1]);
    expect(t.get().runs).toEqual([]);
    expect(t.u.busy.has(1)).toBe(true);
    release();
    await p;
    expect(t.u.busy.has(1)).toBe(false);
    expect(t.get().dismissed).toHaveLength(1);
  });

  it("puts the row back with its error when invoke rejects", async () => {
    const t = setup(() => Promise.reject("nope"));
    await dismissRun({ kind: "dismiss", repo: "O/r", runId: 1 }, t.deps);
    expect(t.get().runs.map((r) => r.runId)).toEqual([1]);
    expect(t.get().dismissed).toEqual([]);
    expect(t.u.errors.get(1)).toBe("nope");
    expect(t.u.busy.has(1)).toBe(false);
    expect(t.toast).not.toHaveBeenCalled();
  });

  it("does not move a row back that a fresh list already replaced", async () => {
    let fail!: (e: string) => void;
    const t = setup(() => new Promise<void>((_, rej) => (fail = rej)));
    const p = dismissRun({ kind: "dismiss", repo: "O/r", runId: 1 }, t.deps);
    t.deps.setState(state([]));
    fail("late");
    await p;
    expect(t.get().runs).toEqual([]);
    expect(t.toast).toHaveBeenCalledWith("late");
  });

  it("undismisses at once too", async () => {
    let st = state([], { dismissed: [approval(1, ["a"])] });
    await dismissRun({ kind: "undismiss", repo: "O/r", runId: 1 }, { invoke: async () => {}, getState: () => st, setState: (s) => (st = s), paint: () => {}, toast: () => {}, ui: ui() });
    expect(st.runs.map((r) => r.runId)).toEqual([1]);
  });
});
