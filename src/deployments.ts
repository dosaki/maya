import { formatAge } from "./format";
import type { DeploymentRun, DeploymentState } from "./types";

/** What the pane remembers between repaints: a click in flight and why the last one failed, per run, and whether the dismissed rows show. */
export interface RowUi {
  busy: Set<number>;
  errors: Map<number, string>;
  showDismissed: boolean;
}

export type DeploymentAction =
  | { kind: "open-run"; repo: string; runId: number }
  | { kind: "open-blocker"; repo: string; runId: number }
  /** `environmentIds` are the environments the row showed; the backend refuses if they changed. */
  | { kind: "approve"; repo: string; runId: number; environmentIds: number[] }
  | { kind: "reject"; repo: string; runId: number; environmentIds: number[] }
  /** Off the list, and back: Maya only, GitHub is not told. */
  | { kind: "dismiss"; repo: string; runId: number }
  | { kind: "undismiss"; repo: string; runId: number }
  | { kind: "toggle-dismissed" }
  | { kind: "git-settings" };

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
}

function button(className: string, action: string, text: string, pendingName?: string): HTMLButtonElement {
  const b = el("button", className, text);
  b.type = "button";
  b.dataset.action = action;
  if (pendingName) b.dataset.pending = pendingName;
  return b;
}

/** The runs that wait on the user's click; blocked runs wait on another run. */
export function approvalCount(runs: DeploymentRun[]): number {
  return runs.filter((r) => r.wait.kind === "approval").length;
}

/** `state` without the run `repo`/`runId`, once it has been approved or rejected. */
export function withoutRun(state: DeploymentState, repo: string, runId: number): DeploymentState {
  return { ...state, runs: state.runs.filter((r) => !(r.repo === repo && r.runId === runId)) };
}

/** `state` with the run moved to the dismissed list (or back to the waiting runs); `s` itself when the run is not in the other list. */
export function moveRun(s: DeploymentState, repo: string, runId: number, toDismissed: boolean): DeploymentState {
  const from = toDismissed ? s.runs : s.dismissed;
  const run = from.find((r) => r.repo === repo && r.runId === runId);
  if (!run) return s;
  const rest = from.filter((r) => r !== run);
  return toDismissed ? { ...s, runs: rest, dismissed: [run, ...s.dismissed] } : { ...s, runs: [run, ...s.runs], dismissed: rest };
}

/** What `dismissRun` needs from the app: the backend call, the list it moves rows in, and the repaint. */
export interface DismissDeps {
  invoke: (command: string, args: { repo: string; runId: number }) => Promise<unknown>;
  getState: () => DeploymentState;
  setState: (s: DeploymentState) => void;
  paint: () => void;
  toast: (message: string) => void;
  ui: RowUi;
}

/**
 * Dismiss or Undismiss: the row moves at once and moves back if the backend
 * refuses, unless a fresh list has replaced it meanwhile. The row stays grey
 * (busy) until the backend answers.
 */
export async function dismissRun(action: { kind: "dismiss" | "undismiss"; repo: string; runId: number }, deps: DismissDeps): Promise<void> {
  const { repo, runId } = action;
  const toDismissed = action.kind === "dismiss";
  const { ui } = deps;
  if (ui.busy.has(runId)) return;
  ui.busy.add(runId);
  ui.errors.delete(runId);
  deps.setState(moveRun(deps.getState(), repo, runId, toDismissed));
  deps.paint();
  try {
    await deps.invoke(toDismissed ? "deployment_dismiss" : "deployment_undismiss", { repo, runId });
  } catch (e) {
    ui.errors.set(runId, String(e));
    deps.setState(moveRun(deps.getState(), repo, runId, !toDismissed));
    const s = deps.getState();
    if (![...s.runs, ...s.dismissed].some((r) => r.repo === repo && r.runId === runId)) deps.toast(String(e));
    ui.busy.delete(runId);
    deps.paint();
    return;
  }
  ui.busy.delete(runId);
  deps.paint();
}

/** A row; a dismissed one is greyed and only offers Undismiss. */
function renderRun(run: DeploymentRun, nowMs: number, ui: RowUi, dismissed = false): HTMLElement {
  const wait = run.wait;
  const root = el("article", dismissed ? "pr deploy deploy--dismissed" : wait.kind === "blocked" ? "pr deploy deploy--blocked" : "pr deploy");
  root.dataset.repo = run.repo;
  root.dataset.runId = String(run.runId);
  if (wait.kind === "approval") root.dataset.environmentIds = wait.environments.map((e) => e.id).join(",");
  const main = el("div", "pr__main");
  const line = el("div", "pr__line");
  const name = el("span", "pr__name");
  const repo = el("span", "pr__repo", run.repo.split("/").pop() ?? run.repo);
  repo.title = run.repo;
  const open = button("deploy__link", "open-run", run.workflow, `deploy-open:${run.runId}`);
  open.title = run.url;
  name.append(repo, open, el("span", "deploy__branch", run.branch));
  line.append(name, el("span", "pr__title", run.title));
  main.append(line);
  if (wait.kind === "blocked") {
    if (wait.by) {
      const by = button("deploy__link", "open-blocker", `Waiting on ${wait.by.sha.slice(0, 7)} ${wait.by.title}`, `deploy-blocker:${run.runId}`);
      by.title = wait.by.url;
      main.append(by);
    } else {
      main.append(el("span", "pr__meta", "Waiting on another deployment"));
    }
  }
  const since = Date.parse(run.since);
  main.append(el("div", "pr__meta", `${run.actor} · waiting ${Number.isFinite(since) ? formatAge(since, nowMs) : "?"}`));
  root.append(main);
  if (wait.kind === "approval" || dismissed) {
    const busy = ui.busy.has(run.runId);
    const error = ui.errors.get(run.runId);
    if (error) main.append(el("div", "deploy__error", error));
    const actions = el("div", "card__actions");
    if (wait.kind === "approval") for (const env of wait.environments) actions.append(el("span", "pr__chip", env.name));
    const buttons = dismissed
      ? [button("card__btn", "undismiss", "Undismiss", `deploy-undismiss:${run.runId}`)]
      : [
          button("card__btn card__btn--quiet", "dismiss", "Dismiss", `deploy-dismiss:${run.runId}`),
          button("card__btn", "reject", "Reject", `deploy-reject:${run.runId}`),
          button("card__btn card__btn--primary", "approve", "Approve", `deploy-approve:${run.runId}`),
        ];
    for (const b of buttons) b.disabled = busy;
    actions.append(...buttons);
    root.append(actions);
  }
  return root;
}

/** "2 dismissed · Show", then the dismissed rows when shown. */
function renderDismissed(runs: DeploymentRun[], nowMs: number, ui: RowUi): HTMLElement[] {
  const line = el("div", "deploy__dismissed", `${runs.length} dismissed · `);
  line.append(button("deploy__link", "toggle-dismissed", ui.showDismissed ? "Hide" : "Show"));
  if (!ui.showDismissed) return [line];
  const list = el("div", "reviews__list");
  for (const run of runs) list.append(renderRun(run, nowMs, ui, true));
  return [line, list];
}

/**
 * The Deployments pane: why it is empty (the main Maya checks, GitHub is off,
 * still checking, nothing waiting) or the last fetch's error above the runs.
 */
export function renderDeployments(state: DeploymentState, nowMs: number, ui: RowUi): HTMLElement {
  const root = el("section", "reviews");
  if (state.assistant) {
    root.append(el("div", "reviews__empty", "Deployments are checked on the main."));
    return root;
  }
  if (state.off) {
    const off = el("div", "reviews__off", "GitHub is off. Turn it on in Settings → Git. ");
    off.append(button("card__btn", "git-settings", "Open Settings"));
    root.append(off);
    return root;
  }
  if (state.error) root.append(el("div", "reviews__error", state.error));
  if (state.runs.length === 0) {
    root.append(el("div", "reviews__empty", state.fetchedAt === null ? "Checking…" : "No deployments are waiting on you."));
  } else {
    const list = el("div", "reviews__list");
    for (const run of state.runs) list.append(renderRun(run, nowMs, ui));
    root.append(list);
  }
  if (state.dismissed.length > 0) root.append(...renderDismissed(state.dismissed, nowMs, ui));
  return root;
}

/** What a click in the Deployments pane means: one of its buttons, or nothing. */
export function deploymentActionFor(target: Element): DeploymentAction | null {
  const btn = target.closest<HTMLElement>("button[data-action]");
  if (btn?.dataset.action === "git-settings") return { kind: "git-settings" };
  if (btn?.dataset.action === "toggle-dismissed") return { kind: "toggle-dismissed" };
  const row = target.closest<HTMLElement>(".deploy");
  const kind = btn?.dataset.action;
  if (!row?.dataset.repo || !row.dataset.runId) return null;
  const runId = Number(row.dataset.runId);
  if (kind === "dismiss" || kind === "undismiss") return { kind, repo: row.dataset.repo, runId };
  if (kind !== "approve" && kind !== "reject" && kind !== "open-run" && kind !== "open-blocker") return null;
  if (kind === "approve" || kind === "reject") {
    const environmentIds = (row.dataset.environmentIds ?? "").split(",").filter(Boolean).map(Number);
    return { kind, repo: row.dataset.repo, runId, environmentIds };
  }
  return { kind, repo: row.dataset.repo, runId };
}
