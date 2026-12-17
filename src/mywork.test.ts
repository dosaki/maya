import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cardActionFor } from "./actions";
import { renderCard } from "./card";
import { makeClickGuard, paintUnder, targetKey } from "./clickguard";
import { actionPrompt, TICK_HINT } from "./mywork-model";
import { HOLD_MS, myWorkCount, OVERLAY_HOLD_MS, QUEUED, renderMyWork, type MyWorkDeps } from "./mywork";
import type { NewSessionPreset } from "./newsession";
import { candidateOf } from "./session-fit";
import type { ActionItem, Card, DeploymentRun, ReviewPr, WorkView } from "./types";

const H = 3_600_000;
const NOW = Date.parse("2026-11-30T12:00:00Z");

const item = (id: string, over: Partial<ActionItem> = {}): ActionItem => ({
  id,
  title: `item ${id}`,
  createdBy: { kind: "you" },
  createdAt: NOW - H,
  updatedAt: NOW - H,
  ...over,
});
const pr = (n: number, over: Partial<ReviewPr> = {}): ReviewPr => ({
  number: n,
  forge: "github",
  repo: "acme/web",
  title: `pr ${n}`,
  author: "omar",
  url: `https://github.com/acme/web/pull/${n}`,
  isDraft: false,
  updatedAt: new Date(NOW - 2 * H).toISOString(),
  reasons: ["review"],
  myReview: null,
  prReview: null,
  prReviewers: [],
  ...over,
});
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
  wait: { kind: "approval", environments: [{ id: 11, name: "production" }, { id: 12, name: "eu" }] },
});
const view = (snap: Partial<WorkView["snapshot"]> = {}, over: Partial<WorkView> = {}): WorkView => ({
  snapshot: { actions: [], prs: [], deployments: [], recent: [], errors: [], deploymentsChecked: true, ...snap },
  mainTooOld: false,
  role: "main",
  canAnswerDeployments: true,
  notice: null,
  ...over,
});
const card = (sessionId: string, over: Partial<Card> = {}): Card => ({
  sessionId,
  pid: 1,
  name: `card ${sessionId}`,
  cwd: "/Users/x/dev/eye",
  state: "idle",
  stateSince: NOW - 90_000,
  snippet: "",
  awaiting: null,
  hasInbox: false,
  harness: "claude-code",
  pr: null,
  context: null,
  ...over,
});
const asking = (sessionId: string): Card =>
  card(sessionId, {
    state: "awaiting",
    awaiting: { kind: "question", detail: "Which one?", questions: [{ question: "Which one?", header: "Pick", options: [{ label: "A", description: "" }, { label: "B", description: "" }], multiSelect: false }] },
  });

function deps(): MyWorkDeps & { invoke: ReturnType<typeof vi.fn> } {
  return {
    invoke: vi.fn(async () => null),
    toast: vi.fn(),
    review: vi.fn(),
    openSession: vi.fn(),
    listDirs: vi.fn(async () => ["/Users/x/dev/eye"]),
    cards: { guard: makeClickGuard(), act: vi.fn(), newSession: vi.fn(), resumeSession: vi.fn() },
    startFor: vi.fn(),
  };
}

let root: HTMLElement;
beforeEach(() => {
  document.body.innerHTML = "";
  root = document.createElement("section");
  root.id = "mywork";
  document.body.append(root);
});

const row = (key: string) => root.querySelector<HTMLElement>(`.todo__row[data-row="${CSS.escape(key)}"]`)!;
const flush = () => new Promise((r) => setTimeout(r, 0));

describe("renderMyWork", () => {
  it("shows To do beside a pair of tabs, Working and Awaiting decision first", () => {
    const v = view({ actions: [item("a"), item("b"), item("d", { closed: { how: "done", by: { kind: "you" }, at: NOW - H } })], prs: [pr(1)] });
    const board = [asking("s1"), card("s2", { state: "awaiting", stateSince: NOW - 10 * H }), card("s3", { state: "completed" }), card("s4"), card("w1", { state: "working", stateSince: NOW - 2 * H }), card("w2", { state: "working", stateSince: NOW - H })];
    renderMyWork(root, v, board, NOW, deps());
    // All four of the board's columns, in its order; styles.css shows the chosen pair, or all four on a wide window.
    const cols = [...root.querySelectorAll<HTMLElement>(".mywork .column")];
    expect(cols.map((c) => c.querySelector(".column__title")?.textContent)).toEqual(["To do", "Idle", "Working", "Awaiting decision", "Completed"]);
    expect(cols.map((c) => c.querySelector(".column__count")?.textContent)).toEqual(["3", "1", "2", "2", "1"]);
    expect(cols.map((c) => c.className)).toEqual(["column column--todo", "column column--idle", "column column--working", "column column--awaiting", "column column--completed"]);
    expect(root.querySelector<HTMLElement>(".mywork__pair")!.dataset.pair).toBe("active");
    // The board's own order: the most recent state change first.
    expect([...cols[2].querySelectorAll<HTMLElement>(".card")].map((c) => c.dataset.sessionId)).toEqual(["w2", "w1"]);
    expect([...cols[3].querySelectorAll<HTMLElement>(".card")].map((c) => c.dataset.sessionId)).toEqual(["s1", "s2"]);
    expect(root.querySelectorAll(".todo__row").length).toBe(4);
    expect(row("action:d").classList.contains("todo__row--done")).toBe(true);
    const tabs = [...root.querySelectorAll<HTMLButtonElement>(".mywork__tab")];
    expect(tabs.map((t) => t.querySelector(".mywork__tab-name")?.textContent)).toEqual(["Working · Awaiting decision", "Idle · Completed"]);
    // Each tab counts the cards behind it.
    expect(tabs.map((t) => t.querySelector(".mywork__tab-count")?.textContent)).toEqual(["4", "2"]);
    expect(tabs.map((t) => t.getAttribute("aria-pressed"))).toEqual(["true", "false"]);
  });

  it("the Idle · Completed tab picks Idle and Completed, and stays through a repaint", () => {
    const v = view({});
    const board = [card("i1"), card("c1", { state: "completed" }), card("w1", { state: "working" })];
    const d = deps();
    renderMyWork(root, v, board, NOW, d);
    const tabNode = root.querySelector<HTMLElement>(".mywork__tabs");
    const pair = () => root.querySelector<HTMLElement>(".mywork__pair")!.dataset.pair;
    root.querySelector<HTMLButtonElement>(".mywork__tab[data-pair=rest]")!.click();
    expect(pair()).toBe("rest");
    expect([...root.querySelectorAll<HTMLElement>(".column--idle .card")].map((c) => c.dataset.sessionId)).toEqual(["i1"]);
    expect([...root.querySelectorAll(".mywork__tab")].map((t) => t.getAttribute("aria-pressed"))).toEqual(["false", "true"]);
    renderMyWork(root, v, board, NOW + 1000, d);
    expect(pair()).toBe("rest");
    // A repaint patches the tabs in place.
    expect(root.querySelector(".mywork__tabs")).toBe(tabNode);
    root.querySelector<HTMLButtonElement>(".mywork__tab[data-pair=active]")!.click();
    expect(pair()).toBe("active");
  });

  it("switching tabs keeps every column's own node, so each keeps its own scroll", () => {
    const board = [card("i1"), card("w1", { state: "working" })];
    const d = deps();
    renderMyWork(root, view({}), board, NOW, d);
    const before = [...root.querySelectorAll(".mywork__cols .column")];
    root.querySelector<HTMLButtonElement>(".mywork__tab[data-pair=rest]")!.click();
    expect([...root.querySelectorAll(".mywork__cols .column")]).toEqual(before);
    renderMyWork(root, view({}), board, NOW + 1000, d);
    root.querySelector<HTMLButtonElement>(".mywork__tab[data-pair=active]")!.click();
    expect([...root.querySelectorAll(".mywork__cols .column")]).toEqual(before);
  });

  it("the phone shows the Working column when picked", () => {
    renderMyWork(root, view({}), [card("w1", { state: "working" }), card("s2", { state: "awaiting" })], NOW, deps(), { layout: "phone", column: "working" });
    const cols = [...root.querySelectorAll<HTMLElement>(".mywork .column")];
    expect(root.querySelector(".mywork__tabs")).toBeNull();
    expect(cols.map((c) => c.querySelector(".column__title")?.textContent)).toEqual(["Working"]);
    expect([...cols[0].querySelectorAll<HTMLElement>(".card")].map((c) => c.dataset.sessionId)).toEqual(["w1"]);
  });

  it("a_hostile_title_is_text", () => {
    const hostile = "<img src=x onerror=alert(1)>";
    renderMyWork(root, view({ actions: [item("h", { title: hostile, createdBy: { kind: "agent", harness: "codex", label: "<b>x</b>" } })] }), [], NOW, deps());
    expect(root.querySelector("img")).toBeNull();
    expect(root.querySelector("b")).toBeNull();
    expect(row("action:h").querySelector(".todo__title")?.textContent).toBe(hostile);
    expect(row("action:h").querySelector(".todo__meta")?.textContent).toContain("Codex in <b>x</b>");
  });

  it("ticking_an_action_item_closes_it", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [item("a1")] }), [], NOW, d);
    const tick = row("action:a1").querySelector<HTMLButtonElement>("button.tick")!;
    expect(tick.getAttribute("aria-label")).toBe("Done: item a1");
    tick.click();
    expect(d.invoke).toHaveBeenCalledWith("work_close", { id: "a1", how: "done" });
  });

  it("ticking_a_done_item_reopens_it", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [item("a1", { closed: { how: "done", by: { kind: "you" }, at: NOW - 40 * 60_000 } })] }), [], NOW, d);
    const r = row("action:a1");
    expect(r.querySelector(".todo__meta")?.textContent).toContain("done 40m ago");
    const tick = r.querySelector<HTMLButtonElement>("button.tick")!;
    expect(tick.classList.contains("tick--done")).toBe(true);
    expect(tick.getAttribute("aria-pressed")).toBe("true");
    tick.click();
    expect(d.invoke).toHaveBeenCalledWith("work_reopen", { id: "a1" });
  });

  it("auto rows' tick is inert, with its hint as title", () => {
    const d = deps();
    const v = view({ prs: [pr(1)], deployments: [run(9)], recent: [{ kind: "review", key: "https://github.com/acme/web/pull/5", title: "old", line: "acme/web #5 · omar", why: "you approved", at: NOW - 3 * H }] });
    renderMyWork(root, v, [], NOW, d);
    const review = row("https://github.com/acme/web/pull/1").querySelector<HTMLElement>(".tick")!;
    expect(review.tagName).toBe("SPAN");
    expect(review.classList.contains("tick--auto")).toBe(true);
    expect(review.title).toBe(TICK_HINT.review);
    expect(row("9").querySelector<HTMLElement>(".tick")!.title).toBe(TICK_HINT.deployment);
    review.click();
    const done = row("https://github.com/acme/web/pull/5");
    expect(done.querySelector(".tick")?.tagName).toBe("SPAN");
    expect(done.querySelector(".todo__meta")?.textContent).toContain("you approved");
    done.querySelector<HTMLElement>(".tick")!.click();
    expect(d.invoke).not.toHaveBeenCalled();
  });

  it("buttons_are_icons_with_labels", () => {
    const linked = item("a", { source: { machine: "mac", dir: "/w", harness: "claude-code", session: "s1" } });
    const mine = pr(2, { reasons: ["assigned"], prReview: "approved", prReviewers: ["priya"] });
    const asked = pr(3, { reasons: ["assigned"], prReview: "changesRequested", prReviewers: ["priya"] });
    const v = view({ actions: [linked], prs: [pr(1), mine, asked], deployments: [run(9)] });
    renderMyWork(root, v, [card("s1"), card("s2", { pr: { number: 2, url: mine.url, state: "open", forge: "github" } as Card["pr"] })], NOW, deps());
    const buttons = [...root.querySelectorAll<HTMLButtonElement>(".todo__row button, .todo__add button")];
    expect(buttons.length).toBeGreaterThan(0);
    for (const b of buttons) {
      expect(b.getAttribute("aria-label"), b.outerHTML).toBeTruthy();
      expect(b.querySelector("svg"), b.outerHTML).not.toBeNull();
      expect(b.textContent?.trim(), b.outerHTML).toBe("");
    }
    const labels = (key: string) => [...row(key).querySelectorAll(".todo__acts button")].map((b) => b.getAttribute("aria-label"));
    expect(labels("action:a")).toEqual(["Start a session for this", "Open session", "Edit"]);
    expect(labels(pr(1).url)).toEqual(["Review", "Open on GitHub"]);
    expect(labels(mine.url)).toEqual(["Open session", "Open on GitHub"]);
    expect(labels(asked.url)).toEqual(["Address the review", "Open on GitHub"]);
    expect(labels("9")).toEqual(["Approve", "Reject"]);
    expect(root.querySelector(".todo__add button")?.getAttribute("aria-label")).toBe("More: detail, link, folder");
  });

  it("awaiting_and_completed_use_render_card", () => {
    const d = deps();
    const c = asking("s1");
    const done = card("s3", { state: "completed", snippet: "All green." });
    renderMyWork(root, view(), [c, done], NOW, d);
    const shown = root.querySelector<HTMLElement>(".column--awaiting .card")!;
    expect(shown.outerHTML).toBe(renderCard(c, NOW).outerHTML);
    const option = shown.querySelector<HTMLButtonElement>("[data-action=answer]")!;
    option.click();
    expect(d.cards.act).toHaveBeenCalledWith(option);
    expect(cardActionFor(option)).toMatchObject({ kind: "answer", sessionId: "s1", optionIndex: 0 });
    // Completed is behind the Idle · Completed tab.
    root.querySelector<HTMLButtonElement>(".mywork__tab[data-pair=rest]")!.click();
    expect(root.querySelector(".column--completed .card")!.outerHTML).toBe(renderCard(done, NOW).outerHTML);
  });

  it("the Sessions row's buttons do what the Idle column's do", () => {
    const d = deps();
    renderMyWork(root, view(), [], NOW, d);
    const sessions = root.querySelector(".todo__sessions")!;
    const add = sessions.querySelector<HTMLButtonElement>(".column__add[data-action=new-session]")!;
    const resume = sessions.querySelector<HTMLButtonElement>(".column__add[data-action=resume-session]")!;
    expect(resume.querySelector("svg.icon-resume")).not.toBeNull();
    add.click();
    resume.click();
    expect(d.cards.newSession).toHaveBeenCalledTimes(1);
    expect(d.cards.resumeSession).toHaveBeenCalledTimes(1);
  });

  it("repaint_keeps_nodes", () => {
    const d = deps();
    const v = view({ actions: [item("a"), item("b")], prs: [pr(1)] });
    const board = [asking("s1")];
    renderMyWork(root, v, board, NOW, d);
    const before = [row("action:a"), row("action:b"), row(pr(1).url), root.querySelector(".card")];
    const input = root.querySelector<HTMLInputElement>(".todo__input")!;
    input.value = "half typed";
    renderMyWork(root, view({ actions: [item("c", { createdAt: NOW }), item("a"), item("b")], prs: [pr(1)] }), board, NOW + 1000, d);
    expect([row("action:a"), row("action:b"), row(pr(1).url), root.querySelector(".card")]).toEqual(before);
    expect(root.querySelector<HTMLInputElement>(".todo__input")).toBe(input);
    expect(input.value).toBe("half typed");
    expect(root.querySelectorAll(".mywork").length).toBe(1);
  });

  it("too_old_main_message", () => {
    renderMyWork(root, view({ actions: [item("a")] }, { mainTooOld: true, role: "assistant" }), [asking("s1")], NOW, deps());
    expect(root.querySelector(".column--todo")?.textContent).toContain("Your main Maya is too old for My Work.");
    expect(root.querySelector(".todo__row")).toBeNull();
    expect(root.querySelector(".todo__add")).toBeNull();
    expect(root.querySelector(".column--awaiting .card")).not.toBeNull();
  });

  it("shows the notice and the forge errors at the top of the list", () => {
    renderMyWork(root, view({ errors: [{ forge: "gitlab", message: "GitLab check failed: 401" }] }, { notice: "The list could not be read." }), [], NOW, deps());
    const lines = [...root.querySelectorAll(".column--todo .todo__notice, .column--todo .reviews__error")].map((n) => n.textContent);
    expect(lines).toEqual(["The list could not be read.", "GitLab check failed: 401"]);
  });

  it("a deployment it cannot answer has its buttons off, saying where to answer", () => {
    const d = deps();
    renderMyWork(root, view({ deployments: [run(9)] }, { role: "assistant", canAnswerDeployments: false }), [], NOW, d);
    const [approve, reject] = [...row("9").querySelectorAll<HTMLButtonElement>(".todo__acts button")];
    for (const [b, label] of [[approve, "Approve"], [reject, "Reject"]] as const) {
      expect(b.disabled).toBe(true);
      expect(b.title).toBe("Answer it on the main");
      expect(b.getAttribute("aria-label")).toBe(label);
    }
  });

  it("approve and reject answer the deployment with the environments shown", async () => {
    const d = deps();
    renderMyWork(root, view({ deployments: [run(9)] }), [], NOW, d);
    row("9").querySelector<HTMLButtonElement>("[aria-label=Reject]")!.click();
    expect(d.invoke).toHaveBeenCalledWith("work_deployment", { repo: "acme/billing-api", runId: 9, environmentIds: [11, 12], approve: false });
    // In flight: the row's buttons wait for the answer.
    expect(row("9").querySelector<HTMLButtonElement>("[aria-label=Approve]")!.disabled).toBe(true);
    await flush();
    expect(row("9").querySelector<HTMLButtonElement>("[aria-label=Approve]")!.disabled).toBe(false);
    row("9").querySelector<HTMLButtonElement>("[aria-label=Approve]")!.click();
    expect(d.invoke).toHaveBeenLastCalledWith("work_deployment", { repo: "acme/billing-api", runId: 9, environmentIds: [11, 12], approve: true });
  });

  it("drops a row click just after a repaint moved a row under the pointer", () => {
    const d = deps();
    renderMyWork(root, view({ deployments: [run(9)] }), [], NOW, d);
    d.cards.guard.markPaint(Date.now());
    row("9").querySelector<HTMLButtonElement>("[aria-label=Approve]")!.click();
    expect(d.invoke).not.toHaveBeenCalled();
  });

  it("a repaint that slides another row's Approve under the pointer drops the click", async () => {
    const d = deps();
    const older = { ...run(9), since: new Date(NOW - 3 * H).toISOString() };
    const newer = { ...run(10), since: new Date(NOW - H).toISOString() };
    renderMyWork(root, view({ deployments: [older] }), [], NOW, d);
    // The pointer rests on the first row's Approve, wherever that row is.
    const under = () => root.querySelector(".todo__row--deployment [aria-label=Approve]");
    const approve = (key: string) => row(key).querySelector("[aria-label=Approve]");
    expect(targetKey(under())).toBe("9:todo-approve");
    renderMyWork(root, view({ deployments: [older, newer] }), [], NOW, d);
    expect(targetKey(approve("10"))).not.toBe(targetKey(approve("9")));

    // A repaint that leaves the same row under the pointer: the click goes through.
    expect(targetKey(under())).toBe("10:todo-approve");
    paintUnder(d.cards.guard, { x: 1, y: 1 }, () => renderMyWork(root, view({ deployments: [older, newer] }), [], NOW, d), () => under());
    (under() as HTMLButtonElement).click();
    expect(d.invoke).toHaveBeenCalledWith("work_deployment", expect.objectContaining({ runId: 10 }));
    d.invoke.mockClear();
    await flush();

    // A newer run arrives on top: run 11's Approve slides under the pointer, and the click is dropped.
    const newest = { ...run(11), since: new Date(NOW - 60_000).toISOString() };
    paintUnder(d.cards.guard, { x: 1, y: 1 }, () => renderMyWork(root, view({ deployments: [older, newer, newest] }), [], NOW, d), () => under());
    expect(targetKey(under())).toBe("11:todo-approve");
    (under() as HTMLButtonElement).click();
    expect(d.invoke).not.toHaveBeenCalled();
  });

  it("review, open on the forge and open session go where the row points", () => {
    const d = deps();
    const linked = item("a", { source: { machine: "laptop", dir: "/w", harness: "codex", session: "gone" } });
    renderMyWork(root, view({ actions: [linked], prs: [pr(1, { forge: "gitlab", repo: "g/sub/r" })] }), [], NOW, d);
    const r = row(pr(1).url);
    r.querySelector<HTMLButtonElement>("[aria-label=Review]")!.click();
    expect(d.review).toHaveBeenCalledWith(expect.objectContaining({ number: 1, repo: "g/sub/r" }));
    r.querySelector<HTMLButtonElement>("[aria-label='Open on GitLab']")!.click();
    expect(d.invoke).toHaveBeenCalledWith("open_review_pr", { forge: "gitlab", repo: "g/sub/r", number: 1 });
    row("action:a").querySelector<HTMLButtonElement>("[aria-label='Open session']")!.click();
    expect(d.openSession).toHaveBeenCalledWith({ kind: "history", machine: "laptop", dir: "/w", harness: "codex", session: "gone" });
  });

  it("an open action item offers Start, which hands its preset to startFor", () => {
    const d = deps();
    const a = item("a", { title: "Rotate the token", link: "https://x/1", source: { machine: "Laptop", dir: "/d/maya", harness: "codex" } });
    renderMyWork(root, view({ actions: [a] }), [], NOW, d);
    row("action:a").querySelector<HTMLButtonElement>("[aria-label='Start a session for this']")!.click();
    expect(d.startFor).toHaveBeenCalledTimes(1);
    // A prompt for an agent to do the item, not the item's own words.
    expect(d.startFor).toHaveBeenCalledWith({ prompt: actionPrompt(a, ""), machine: "Laptop", path: "/d/maya", sendTo: { sessions: [], picked: null, newLabel: "New session" } });
  });

  it("Start uses the Start prompt from Settings", () => {
    const d = { ...deps(), actionPrompt: () => "/fix {title} ({link})" };
    renderMyWork(root, view({ actions: [item("a", { title: "Rotate the token", link: "https://x/1" })] }), [], NOW, d);
    row("action:a").querySelector<HTMLButtonElement>("[aria-label='Start a session for this']")!.click();
    expect(d.startFor).toHaveBeenCalledWith(expect.objectContaining({ prompt: "/fix Rotate the token (https://x/1)" }));
  });

  it("done items and other rows have no Start", () => {
    const done = item("d", { closed: { how: "done", by: { kind: "you" }, at: NOW - H } });
    const mine = pr(2, { reasons: ["assigned"], prReview: "approved", prReviewers: ["priya"] });
    renderMyWork(root, view({ actions: [done], prs: [pr(1), mine], deployments: [run(9)] }), [], NOW, deps());
    expect(root.querySelectorAll("[aria-label='Start a session for this']").length).toBe(0);
  });

  it("Enter in the add box adds an item, with the More fields when open", async () => {
    const d = deps();
    renderMyWork(root, view(), [], NOW, d);
    const input = root.querySelector<HTMLInputElement>(".todo__input")!;
    input.value = "  ";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(d.invoke).not.toHaveBeenCalled();
    input.value = "Rotate the token";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(d.invoke).toHaveBeenCalledWith("work_add", { title: "Rotate the token", detail: null, link: null, dir: null });
    await flush();
    expect(input.value).toBe("");

    root.querySelector<HTMLButtonElement>("[aria-label='More: detail, link, folder']")!.click();
    await flush();
    const more = root.querySelector<HTMLElement>(".todo__more")!;
    expect([...more.querySelectorAll("option")].map((o) => o.value)).toEqual(["", "/Users/x/dev/eye"]);
    input.value = "Read it";
    more.querySelector<HTMLTextAreaElement>("textarea")!.value = "the detail";
    more.querySelector<HTMLInputElement>("input[name=link]")!.value = "https://example.com/a";
    more.querySelector<HTMLSelectElement>("select")!.value = "/Users/x/dev/eye";
    more.querySelector<HTMLButtonElement>("[data-action=todo-add]")!.click();
    expect(d.invoke).toHaveBeenLastCalledWith("work_add", { title: "Read it", detail: "the detail", link: "https://example.com/a", dir: "/Users/x/dev/eye" });
  });

  it("the Edit form saves, cancels and deletes", async () => {
    const d = deps();
    const v = view({ actions: [item("a", { detail: "why", link: "https://example.com/x" })] });
    renderMyWork(root, v, [], NOW, d);
    row("action:a").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    const form = row("action:a").querySelector<HTMLFormElement>("form.todo__edit")!;
    expect(form.querySelector<HTMLInputElement>("input[name=title]")!.value).toBe("item a");
    expect(form.querySelector<HTMLTextAreaElement>("textarea[name=detail]")!.value).toBe("why");
    expect(form.querySelector<HTMLInputElement>("input[name=link]")!.value).toBe("https://example.com/x");
    // A repaint while editing keeps the form and what was typed.
    form.querySelector<HTMLInputElement>("input[name=title]")!.value = "item A";
    renderMyWork(root, v, [], NOW + 1000, d);
    expect(row("action:a").querySelector("form.todo__edit")).toBe(form);
    form.querySelector<HTMLButtonElement>("[data-action=todo-save]")!.click();
    expect(d.invoke).toHaveBeenCalledWith("work_edit", { id: "a", title: "item A", detail: "why", link: "https://example.com/x", due: null });
    await flush();
    expect(row("action:a").querySelector("form.todo__edit")).toBeNull();

    row("action:a").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    row("action:a").querySelector<HTMLButtonElement>("[data-action=todo-cancel]")!.click();
    expect(row("action:a").querySelector("form.todo__edit")).toBeNull();

    row("action:a").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    row("action:a").querySelector<HTMLButtonElement>("[data-action=todo-delete]")!.click();
    expect(d.invoke).toHaveBeenLastCalledWith("work_close", { id: "a", how: "deleted" });
  });

  it("a_row_turns_due_on_the_next_paint", () => {
    const d = deps();
    const v = view({ actions: [item("a", { createdAt: NOW - 5 * H }), item("b", { createdAt: NOW - H, due: NOW + 60_000 })] });
    renderMyWork(root, v, [], NOW, d);
    expect([...root.querySelectorAll<HTMLElement>(".todo__row")].map((r) => r.dataset.row)).toEqual(["action:b", "action:a"]);
    expect(row("action:b").classList.contains("is-due")).toBe(false);
    expect(row("action:b").querySelector(".todo__due")!.textContent).toMatch(/^due /);
    expect(row("action:b").querySelector("[data-action=todo-snooze]")).toBeNull();
    // The clock moves on with no new snapshot.
    renderMyWork(root, v, [], NOW + 120_000, d);
    expect(row("action:b").classList.contains("is-due")).toBe(true);
    expect(row("action:b").querySelector(".todo__due")).not.toBeNull();
    expect([...row("action:b").querySelectorAll<HTMLElement>("[data-action=todo-snooze]")].map((b) => b.dataset.snooze)).toEqual(["15m", "1h", "tomorrow"]);
    expect(row("action:b").querySelector<HTMLElement>("[data-action=todo-snooze]")!.dataset.pending).toBe("work-snooze:action:b");
  });

  it("snooze sends work_due with the chosen time", async () => {
    const d = deps();
    renderMyWork(root, view({ actions: [item("a", { due: NOW - 1000 })] }), [], NOW, d);
    vi.spyOn(Date, "now").mockReturnValue(NOW);
    row("action:a").querySelector<HTMLButtonElement>("[data-snooze='1h']")!.click();
    expect(d.invoke).toHaveBeenCalledWith("work_due", { id: "a", due: NOW + 3_600_000 });
    await flush();
    row("action:a").querySelector<HTMLButtonElement>("[data-snooze=tomorrow]")!.click();
    const t = new Date(NOW);
    expect(d.invoke).toHaveBeenLastCalledWith("work_due", { id: "a", due: new Date(t.getFullYear(), t.getMonth(), t.getDate() + 1, 9, 0).getTime() });
    vi.restoreAllMocks();
  });

  it("snooze counts from the click, not from the last paint", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [item("a", { due: NOW - 1000 })] }), [], NOW, d);
    const later = NOW + 3 * 3_600_000;
    const spy = vi.spyOn(Date, "now").mockReturnValue(later);
    try {
      row("action:a").querySelector<HTMLButtonElement>("[data-snooze='15m']")!.click();
    } finally {
      spy.mockRestore();
    }
    expect(d.invoke).toHaveBeenCalledWith("work_due", { id: "a", due: later + 15 * 60_000 });
  });

  it("saving an untouched due time sends the stored one, seconds and all", async () => {
    const d = deps();
    const due = new Date(2026, 11, 18, 15, 0, 42, 500).getTime();
    renderMyWork(root, view({ actions: [item("a", { due })] }), [], NOW, d);
    row("action:a").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    row("action:a").querySelector<HTMLButtonElement>("[data-action=todo-save]")!.click();
    expect(d.invoke).toHaveBeenCalledWith("work_edit", expect.objectContaining({ id: "a", due }));
  });

  it("the edit form sets and clears the due time", async () => {
    const d = deps();
    const due = new Date(2026, 11, 18, 15, 0).getTime();
    const v = view({ actions: [item("a", { due })] });
    renderMyWork(root, v, [], NOW, d);
    row("action:a").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    const input = row("action:a").querySelector<HTMLInputElement>("input.todo-due-input")!;
    expect(input.type).toBe("datetime-local");
    expect(input.value).toBe("2026-12-18T15:00");
    input.value = "2026-12-19T09:30";
    row("action:a").querySelector<HTMLButtonElement>("[data-action=todo-save]")!.click();
    expect(d.invoke).toHaveBeenLastCalledWith("work_edit", { id: "a", title: "item a", detail: null, link: null, due: new Date(2026, 11, 19, 9, 30).getTime() });
    await flush();
    row("action:a").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    const again = row("action:a").querySelector<HTMLInputElement>("input.todo-due-input")!;
    again.value = "";
    row("action:a").querySelector<HTMLButtonElement>("[data-action=todo-save]")!.click();
    expect(d.invoke).toHaveBeenLastCalledWith("work_edit", { id: "a", title: "item a", detail: null, link: null, due: null });
  });

  it("a failed command says why", async () => {
    const d = deps();
    d.invoke.mockRejectedValueOnce("no such action item");
    renderMyWork(root, view({ actions: [item("a")] }), [], NOW, d);
    row("action:a").querySelector<HTMLButtonElement>("button.tick")!.click();
    await flush();
    expect(d.toast).toHaveBeenCalledWith("no such action item");
  });

  it("on a desktop assistant Open on the forge opens the row's address and Review needs the PR on its own list", () => {
    const d = { ...deps(), canReview: vi.fn((p: ReviewPr) => p.number === 2) };
    renderMyWork(root, view({ prs: [pr(1), pr(2)] }, { role: "assistant" }), [], NOW, d);
    row(pr(1).url).querySelector<HTMLButtonElement>("[aria-label='Open on GitHub']")!.click();
    expect(d.invoke).toHaveBeenCalledWith("open_url", { url: pr(1).url });
    const review = row(pr(1).url).querySelector<HTMLButtonElement>("[aria-label=Review]")!;
    expect(review.disabled).toBe(true);
    expect(review.title).toBe("Connect GitHub on this Maya to review here");
    review.click();
    expect(d.review).not.toHaveBeenCalled();
    const ok = row(pr(2).url).querySelector<HTMLButtonElement>("[aria-label=Review]")!;
    expect(ok.disabled).toBe(false);
    ok.click();
    expect(d.review).toHaveBeenCalledWith(expect.objectContaining({ number: 2 }));
  });

  it("a change an assistant queued for its main says so; a main's does not", async () => {
    const d = deps();
    renderMyWork(root, view({ actions: [item("a")] }, { role: "assistant" }), [], NOW, d);
    row("action:a").querySelector<HTMLButtonElement>("button.tick")!.click();
    await flush();
    expect(d.toast).toHaveBeenCalledWith(QUEUED);
    const answered = deps();
    answered.invoke.mockResolvedValue(item("a"));
    renderMyWork(root, view({ actions: [item("a")] }, { role: "assistant" }), [], NOW, answered);
    row("action:a").querySelector<HTMLButtonElement>("button.tick")!.click();
    await flush();
    expect(answered.toast).not.toHaveBeenCalled();
    const main = deps();
    renderMyWork(root, view({ actions: [item("a")] }), [], NOW, main);
    row("action:a").querySelector<HTMLButtonElement>("button.tick")!.click();
    await flush();
    expect(main.toast).not.toHaveBeenCalled();
  });
});

describe("My Work's buttons offer the running session that fits", () => {
  const start = (key: string) => row(key).querySelector<HTMLButtonElement>("[aria-label='Start a session for this']")!.click();
  const presetOf = (d: MyWorkDeps) => (d.startFor as ReturnType<typeof vi.fn>).mock.calls[0]![0] as NewSessionPreset;

  it("▷ on an action item picks the session that added it, and offers New session", () => {
    const d = deps();
    const a = item("a", { title: "Rotate the token", source: { machine: "mac", dir: "/w", harness: "claude-code", session: "s1" } });
    renderMyWork(root, view({ actions: [a] }), [card("s2", { cwd: "/elsewhere" }), card("s1", { cwd: "/w" })], NOW, d);
    start("action:a");
    const p = presetOf(d);
    expect(p.prompt).toBe(actionPrompt(a, ""));
    expect(p.machine).toBe("mac");
    expect(p.path).toBe("/w");
    expect(p.sendTo?.picked).toBe("s1");
    expect(p.sendTo?.newLabel).toBe("New session");
    expect(p.sendTo?.sessions.map((c) => c.sessionId)).toEqual(["s1", "s2"]);
    expect(p.sendTo?.onNew).toBeUndefined();
  });

  it("▷ takes a local session as this Maya's: an item added on another Maya does not pick it by project", () => {
    const d = { ...deps(), pickSession: vi.fn(async () => null) };
    const a = item("a", { source: { machine: "Laptop", dir: "/w", harness: "claude-code" } });
    renderMyWork(root, view({ actions: [a] }, { machine: "Mac" }), [card("l", { cwd: "/w" })], NOW, d);
    start("action:a");
    expect(presetOf(d).sendTo?.picked).toBeNull();
  });

  it("▷ with no running session lists none and picks New", () => {
    const d = { ...deps(), pickSession: vi.fn(async () => null) };
    renderMyWork(root, view({ actions: [item("a")] }), [], NOW, d);
    start("action:a");
    const p = presetOf(d);
    expect(p.sendTo?.sessions).toEqual([]);
    expect(p.sendTo?.picked).toBeNull();
    expect(p.sendTo?.check).toBeUndefined();
    expect(d.pickSession).not.toHaveBeenCalled();
  });

  it("a tie asks Maya's brain once, with the tied sessions", async () => {
    const answer = { session: "older", why: "It is on that branch" };
    const d = { ...deps(), pickSession: vi.fn(async () => answer) };
    const a = item("a", { title: "Rotate the token", source: { machine: "", dir: "/Users/x/dev/eye", harness: "claude-code" } });
    const older = card("older", { stateSince: NOW - 2 * H });
    const newer = card("newer", { stateSince: NOW - H });
    const away = card("away", { cwd: "/Users/x/dev/other" });
    renderMyWork(root, view({ actions: [a] }), [older, away, newer], NOW, d);
    start("action:a");
    const p = presetOf(d);
    expect(p.sendTo?.picked).toBe("newer");
    expect(d.pickSession).toHaveBeenCalledTimes(1);
    expect(d.pickSession).toHaveBeenCalledWith("Rotate the token", [candidateOf(newer), candidateOf(older)]);
    await expect(p.sendTo?.check).resolves.toEqual(answer);
  });

  it("with no rule matched, the brain gets every session that may be picked", () => {
    const d = { ...deps(), pickSession: vi.fn(async () => null) };
    const idle = card("idle", { cwd: "/Users/x/dev/other" });
    const waiting = asking("waiting");
    renderMyWork(root, view({ actions: [item("a", { title: "Rotate the token" })] }), [idle, waiting], NOW, d);
    start("action:a");
    expect(presetOf(d).sendTo?.picked).toBeNull();
    expect(d.pickSession).toHaveBeenCalledWith("Rotate the token", [candidateOf(idle)]);
  });

  it("without a brain (the phone) a tie takes the most recent and asks nothing", () => {
    const d = deps();
    const a = item("a", { source: { machine: "", dir: "/Users/x/dev/eye", harness: "claude-code" } });
    renderMyWork(root, view({ actions: [a] }), [card("older", { stateSince: NOW - 2 * H }), card("newer", { stateSince: NOW - H })], NOW, d);
    start("action:a");
    const p = presetOf(d);
    expect(p.sendTo?.picked).toBe("newer");
    expect(p.sendTo?.check).toBeUndefined();
  });

  it("Review with a fitting session opens the form with the review prompt; New review session reviews as before", async () => {
    const d = { ...deps(), reviewPrompt: vi.fn(async () => "Review this PR."), pickSession: vi.fn(async () => null) };
    const web = card("web", { cwd: "/Users/x/dev/web" });
    renderMyWork(root, view({ prs: [pr(1)] }), [web], NOW, d);
    row(pr(1).url).querySelector<HTMLButtonElement>("[aria-label=Review]")!.click();
    await flush();
    expect(d.reviewPrompt).toHaveBeenCalledWith(expect.objectContaining({ number: 1, repo: "acme/web" }));
    expect(d.review).not.toHaveBeenCalled();
    const p = presetOf(d);
    expect(p.prompt).toBe("Review this PR.");
    expect(p.sendTo?.picked).toBe("web");
    expect(p.sendTo?.newLabel).toBe("New review session");
    expect(d.pickSession).not.toHaveBeenCalled();
    p.sendTo?.onNew?.();
    expect(d.review).toHaveBeenCalledWith(expect.objectContaining({ number: 1 }));
  });

  it("Review with no running session reviews at once", () => {
    const d = { ...deps(), reviewPrompt: vi.fn(async () => "Review this PR.") };
    renderMyWork(root, view({ prs: [pr(1)] }), [], NOW, d);
    row(pr(1).url).querySelector<HTMLButtonElement>("[aria-label=Review]")!.click();
    expect(d.review).toHaveBeenCalledWith(expect.objectContaining({ number: 1 }));
    expect(d.reviewPrompt).not.toHaveBeenCalled();
    expect(d.startFor).not.toHaveBeenCalled();
  });

  it("Review with no running session waits with a spinner and drops a second click", async () => {
    vi.useFakeTimers();
    try {
      const d = { ...deps(), reviewPrompt: vi.fn(async () => "Review this PR.") };
      let started!: () => void;
      d.review = vi.fn(() => new Promise<void>((r) => (started = r)));
      renderMyWork(root, view({ prs: [pr(1)] }), [], NOW, d);
      const button = () => row(pr(1).url).querySelector<HTMLButtonElement>("[aria-label=Review]")!;
      button().click();
      expect(d.review).toHaveBeenCalledTimes(1);
      // A second click before the spinner shows, past the click guard's window.
      vi.setSystemTime(Date.now() + 1000);
      button().click();
      expect(d.review).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(150);
      expect(button().classList.contains("is-pending")).toBe(true);
      expect(button().getAttribute("aria-busy")).toBe("true");
      started();
      await vi.advanceTimersByTimeAsync(1000);
      expect(button().classList.contains("is-pending")).toBe(false);
      expect(button().disabled).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("Review when no rule matched but sessions run asks the brain in the form", async () => {
    const d = { ...deps(), reviewPrompt: vi.fn(async () => "Review this PR."), pickSession: vi.fn(async () => null) };
    const other = card("other", { cwd: "/Users/x/dev/other" });
    renderMyWork(root, view({ prs: [pr(1, { title: "Fix login" })] }), [other], NOW, d);
    row(pr(1).url).querySelector<HTMLButtonElement>("[aria-label=Review]")!.click();
    await flush();
    expect(presetOf(d).sendTo?.picked).toBeNull();
    expect(d.pickSession).toHaveBeenCalledWith("review acme/web #1: Fix login (https://github.com/acme/web/pull/1)", [candidateOf(other)]);
  });

  it("Review without a review prompt (the phone) reviews as before", () => {
    const d = deps();
    renderMyWork(root, view({ prs: [pr(1)] }), [card("web", { cwd: "/Users/x/dev/web" })], NOW, d);
    row(pr(1).url).querySelector<HTMLButtonElement>("[aria-label=Review]")!.click();
    expect(d.review).toHaveBeenCalledTimes(1);
    expect(d.startFor).not.toHaveBeenCalled();
  });

  it("Your PR with changes requested offers Address the review; an approved one does not", () => {
    const d = deps();
    const asked = pr(3, { reasons: ["assigned"], prReview: "changesRequested", prReviewers: ["priya"] });
    const ok = pr(4, { reasons: ["assigned"], prReview: "approved", prReviewers: ["priya"] });
    const onIt = card("on-it", { cwd: "/Users/x/dev/other", pr: { number: 3, url: asked.url, state: "open", forge: "github" } as Card["pr"] });
    renderMyWork(root, view({ prs: [asked, ok] }), [card("web", { cwd: "/Users/x/dev/web" }), onIt], NOW, d);
    const labels = (key: string) => [...row(key).querySelectorAll(".todo__acts button")].map((b) => b.getAttribute("aria-label"));
    expect(labels(asked.url)).toEqual(["Address the review", "Open session", "Open on GitHub"]);
    expect(labels(ok.url)).not.toContain("Address the review");
    row(asked.url).querySelector<HTMLButtonElement>("[aria-label='Address the review']")!.click();
    const p = presetOf(d);
    expect(p.prompt).toBe("Address the review on https://github.com/acme/web/pull/3.");
    expect(p.sendTo?.picked).toBe("on-it");
    expect(p.sendTo?.newLabel).toBe("New session");
  });
});

describe("a search on My Work", () => {
  const titles = () => [...root.querySelectorAll<HTMLElement>(".todo__row")].map((r) => r.dataset.row);
  const cardsIn = (state: string) => [...root.querySelectorAll<HTMLElement>(`.column--${state} .card`)].map((c) => c.dataset.sessionId);

  it("narrows To do and the session columns, and the tabs count what is left", () => {
    const v = view({ actions: [item("a", { title: "Rotate the token" }), item("b", { title: "Write the notes", detail: "for maya 0.68" })], prs: [pr(1, { repo: "acme/maya" })] });
    const board = [card("i1", { cwd: "/Users/x/dev/maya" }), card("i2", { cwd: "/Users/x/dev/coral" }), card("w1", { state: "working", cwd: "/Users/x/dev/coral" })];
    renderMyWork(root, v, board, NOW, deps(), { query: "maya" });
    // "maya" is in b's detail and the PR's repository, not in a.
    expect(titles()).toEqual(["action:b", "https://github.com/acme/web/pull/1"]);
    expect(cardsIn("idle")).toEqual(["i1"]);
    expect(cardsIn("working")).toEqual([]);
    expect(root.querySelector(".column--working .column__empty")?.textContent).toBe("No matches");
    expect([...root.querySelectorAll(".mywork__tab-count")].map((t) => t.textContent)).toEqual(["0", "1"]);
    expect(root.querySelector(".column--todo .column__count")?.textContent).toBe("2");
    expect(myWorkCount(root)).toEqual({ shown: 3, total: 6 });
  });

  it("says No matches in To do when nothing there matches, and a blank search shows everything", () => {
    const v = view({ actions: [item("a", { title: "Rotate the token" })] });
    renderMyWork(root, v, [card("i1")], NOW, deps(), { query: "zzz" });
    expect(titles()).toEqual([]);
    expect(root.querySelector(".column--todo .column__empty")?.textContent).toBe("No matches");
    renderMyWork(root, v, [card("i1")], NOW, deps(), { query: "  " });
    expect(titles()).toEqual(["action:a"]);
    expect(root.querySelector(".column--todo .column__empty")).toBeNull();
  });

  it("a held row the search hides is not drawn as gone", () => {
    vi.useFakeTimers();
    try {
      const d = deps();
      const v = view({ actions: [item("a", { title: "Rotate the token" }), item("b", { title: "Write the notes" })] });
      renderMyWork(root, v, [], NOW, d);
      root.querySelector(".column--todo")!.dispatchEvent(new (typeof PointerEvent === "function" ? PointerEvent : Event)("pointerenter"));
      renderMyWork(root, v, [], NOW, d, { query: "notes" });
      expect(titles()).toEqual(["action:b"]);
      expect(root.querySelector(".todo__row--gone")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("the To do list holds still under the pointer", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  const a = item("a", { createdAt: NOW - H });
  const b = item("b", { createdAt: NOW - 2 * H });
  const c = item("c", { createdAt: NOW - 3 * H });
  const bDone = { ...b, closed: { how: "done" as const, by: { kind: "you" as const }, at: NOW } };
  const order = () => [...root.querySelectorAll<HTMLElement>(".todo__row")].map((r) => r.dataset.row);
  const pointer = (type: string) => {
    const Ev = typeof PointerEvent === "function" ? PointerEvent : Event;
    root.querySelector(".column--todo")!.dispatchEvent(new Ev(type));
  };

  it("a ticked item keeps its place while the pointer is over the list", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d);
    const bNode = row("action:b");
    pointer("pointerenter");
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d);
    expect(order()).toEqual(["action:a", "action:b", "action:c"]);
    expect(row("action:b").classList.contains("todo__row--done")).toBe(true);
    // Patched in place, never rebuilt.
    expect(row("action:b")).toBe(bNode);
  });

  it("the list sorts itself HOLD_MS after the pointer leaves", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d);
    pointer("pointerenter");
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d);
    pointer("pointerleave");
    vi.advanceTimersByTime(HOLD_MS - 1);
    expect(order()).toEqual(["action:a", "action:b", "action:c"]);
    vi.advanceTimersByTime(1);
    expect(order()).toEqual(["action:a", "action:c", "action:b"]);
  });

  it("coming back in before the second is up keeps the hold", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d);
    pointer("pointerenter");
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d);
    pointer("pointerleave");
    vi.advanceTimersByTime(500);
    pointer("pointerenter");
    vi.advanceTimersByTime(1000);
    expect(order()).toEqual(["action:a", "action:b", "action:c"]);
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d);
    expect(order()).toEqual(["action:a", "action:b", "action:c"]);
  });

  it("a touch on the list holds it too", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d, { layout: "phone" });
    root.querySelector(".todo__row")!.dispatchEvent(new (typeof PointerEvent === "function" ? PointerEvent : Event)("pointerdown", { bubbles: true }));
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d, { layout: "phone" });
    expect(order()).toEqual(["action:a", "action:b", "action:c"]);
    pointer("pointerleave");
    vi.advanceTimersByTime(HOLD_MS);
    expect(order()).toEqual(["action:a", "action:c", "action:b"]);
  });

  it("a row that disappears while held stays greyed in place", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d);
    pointer("pointerenter");
    renderMyWork(root, view({ actions: [a, c] }), [], NOW, d);
    expect(order()).toEqual(["action:a", "action:b", "action:c"]);
    const gone = row("action:b");
    expect(gone.classList.contains("todo__row--gone")).toBe(true);
    expect(gone.querySelectorAll("button").length).toBe(0);
    expect(gone.querySelector("[data-action]")).toBeNull();
    // It counts for nothing.
    expect(root.querySelector(".column--todo .column__count")?.textContent).toBe("2");
    pointer("pointerleave");
    vi.advanceTimersByTime(HOLD_MS);
    expect(order()).toEqual(["action:a", "action:c"]);
  });

  it("a new row while held goes last", () => {
    const d = deps();
    const fresh = item("d", { createdAt: NOW - H / 2 });
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d);
    pointer("pointerenter");
    renderMyWork(root, view({ actions: [a, b, c, fresh] }), [], NOW, d);
    expect(order()).toEqual(["action:a", "action:b", "action:c", "action:d"]);
    pointer("pointerleave");
    vi.advanceTimersByTime(HOLD_MS);
    expect(order()).toEqual(["action:d", "action:a", "action:b", "action:c"]);
  });

  // The add box is in the list, so typing there holds it: the item you add
  // must still show at once, where it belongs, not under the done rows.
  const settle = async () => {
    for (let i = 0; i < 10; i++) await Promise.resolve();
  };
  const addVia = async (title: string) => {
    const input = root.querySelector<HTMLInputElement>(".todo__input")!;
    input.value = title;
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await settle();
  };

  it("an item you add while held goes to its place at once, the list arriving after the add returns", async () => {
    const d = deps();
    const fresh = item("d", { title: "Mine", createdAt: NOW });
    d.invoke.mockResolvedValue(fresh);
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d);
    pointer("pointerenter");
    await addVia("Mine");
    renderMyWork(root, view({ actions: [fresh, a, bDone, c] }), [], NOW, d);
    expect(order()).toEqual(["action:d", "action:a", "action:c", "action:b"]);
    // The rest stay held: a tick still keeps its place.
    renderMyWork(root, view({ actions: [fresh, { ...a, closed: bDone.closed }, bDone, c] }), [], NOW, d);
    expect(order()).toEqual(["action:d", "action:a", "action:c", "action:b"]);
  });

  it("an item you add while held goes to its place at once, the list arriving before the add returns", async () => {
    const d = deps();
    const fresh = item("d", { title: "Mine", createdAt: NOW });
    const v = view({ actions: [fresh, a, bDone, c] });
    d.invoke.mockImplementation(async () => {
      // The backend tells the page ("work") before the command answers.
      renderMyWork(root, v, [], NOW, d);
      return fresh;
    });
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d);
    pointer("pointerenter");
    await addVia("Mine");
    expect(order()).toEqual(["action:d", "action:a", "action:c", "action:b"]);
  });

  it("with no pointer over the list, nothing is held", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d);
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d);
    expect(order()).toEqual(["action:a", "action:c", "action:b"]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("the session columns repaint as usual while the list is held", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [card("w1", { state: "working", stateSince: NOW - 2 * H })], NOW, d);
    pointer("pointerenter");
    const board = [card("w1", { state: "working", stateSince: NOW - 2 * H }), card("w2", { state: "working", stateSince: NOW - H })];
    renderMyWork(root, view({ actions: [a, bDone, c] }), board, NOW, d);
    expect([...root.querySelectorAll<HTMLElement>(".column--working .card")].map((c) => c.dataset.sessionId)).toEqual(["w2", "w1"]);
  });

  it("the phone's other columns end the hold", () => {
    const d = deps();
    renderMyWork(root, view({ actions: [a, b, c] }), [], NOW, d, { layout: "phone" });
    pointer("pointerenter");
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d, { layout: "phone", column: "working" });
    renderMyWork(root, view({ actions: [a, bDone, c] }), [], NOW, d, { layout: "phone", column: "todo" });
    expect(order()).toEqual(["action:a", "action:c", "action:b"]);
  });
});

describe("My Work's buttons wait with a spinner, and its ticks show at once", () => {
  function deferred<T>() {
    let resolve!: (v: T) => void;
    let reject!: (e: unknown) => void;
    const promise = new Promise<T>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    return { promise, resolve, reject };
  }
  const closed = { how: "done" as const, by: { kind: "you" as const }, at: NOW - H };
  const named = (scope: Element) => [...scope.querySelectorAll<HTMLElement>("[data-action]")].map((b) => [b.dataset.action, b.dataset.pending ?? null]);

  it("each button has its data-pending name", () => {
    const d = deps();
    const linked = item("a", { link: "https://example.com/x", source: { machine: "", dir: "/w", harness: "claude-code", session: "gone" } });
    const asked = pr(3, { reasons: ["assigned"], prReview: "changesRequested", prReviewers: ["priya"] });
    const v = view({ actions: [linked, item("d", { closed })], prs: [pr(1), asked], deployments: [run(9)] });
    renderMyWork(root, v, [], NOW, d);
    expect(named(row("action:a"))).toEqual([
      ["todo-done", "work-done:action:a"],
      ["todo-link", "work-link:action:a"],
      ["todo-start", null],
      ["todo-open", null],
      ["todo-edit", null],
    ]);
    expect(named(row("action:d"))).toEqual([["todo-reopen", "work-reopen:action:d"]]);
    expect(named(row(pr(1).url))).toEqual([
      ["todo-review", `work-review:${pr(1).url}`],
      ["todo-forge", `work-forge:${pr(1).url}`],
    ]);
    expect(named(row(asked.url))).toEqual([
      ["todo-address", null],
      ["todo-forge", `work-forge:${asked.url}`],
    ]);
    expect(named(row("9"))).toEqual([
      ["todo-approve", "work-approve:9"],
      ["todo-reject", "work-reject:9"],
    ]);
    root.querySelector<HTMLButtonElement>("[data-action=todo-more]")!.click();
    expect(named(root.querySelector(".todo__add")!)).toEqual([["todo-more", null]]);
    expect(named(root.querySelector(".todo__more")!)).toEqual([["todo-add", "work-add"]]);
    row("action:a").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    expect(named(row("action:a").querySelector(".todo__edit")!)).toEqual([
      ["todo-delete", "work-delete:action:a"],
      ["todo-cancel", null],
      ["todo-save", "work-save:action:a"],
    ]);
  });

  it("the clicked button shows its spinner while it waits, through a repaint", async () => {
    vi.useFakeTimers();
    try {
      const d = deps();
      const answer = deferred<unknown>();
      d.invoke.mockReturnValueOnce(answer.promise);
      renderMyWork(root, view({ deployments: [run(77)] }), [], NOW, d);
      const approve = () => row("77").querySelector<HTMLButtonElement>("[aria-label=Approve]")!;
      approve().click();
      expect(approve().classList.contains("is-pending")).toBe(false);
      vi.advanceTimersByTime(150);
      expect(approve().classList.contains("is-pending")).toBe(true);
      // My Work's own repaint puts the marks back after its morph.
      renderMyWork(root, view({ deployments: [run(77)] }), [], NOW + 1000, d);
      expect(approve().classList.contains("is-pending")).toBe(true);
      expect(approve().getAttribute("aria-busy")).toBe("true");
      answer.resolve(null);
      await vi.advanceTimersByTimeAsync(400);
      expect(approve().classList.contains("is-pending")).toBe(false);
      expect(approve().disabled).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("ticks at once", async () => {
    const d = deps();
    const answer = deferred<unknown>();
    d.invoke.mockReturnValueOnce(answer.promise);
    renderMyWork(root, view({ actions: [item("t1")] }), [], NOW, d);
    row("action:t1").querySelector<HTMLButtonElement>("button.tick")!.click();
    expect(d.invoke).toHaveBeenCalledWith("work_close", { id: "t1", how: "done" });
    // Before the command answers.
    expect(row("action:t1").classList.contains("todo__row--done")).toBe(true);
    expect(row("action:t1").querySelector<HTMLElement>("button.tick")!.dataset.action).toBe("todo-reopen");
    answer.resolve(item("t1", { closed: { ...closed, at: NOW } }));
    await flush();
    renderMyWork(root, view({ actions: [item("t1", { closed: { ...closed, at: NOW } })] }), [], NOW, d);
    expect(row("action:t1").classList.contains("todo__row--done")).toBe(true);
  });

  it("reopens at once", async () => {
    const d = deps();
    const answer = deferred<unknown>();
    d.invoke.mockReturnValueOnce(answer.promise);
    renderMyWork(root, view({ actions: [item("t2", { closed })] }), [], NOW, d);
    row("action:t2").querySelector<HTMLButtonElement>("button.tick")!.click();
    expect(d.invoke).toHaveBeenCalledWith("work_reopen", { id: "t2" });
    expect(row("action:t2").classList.contains("todo__row--done")).toBe(false);
    answer.resolve(item("t2"));
    await flush();
  });

  it("undoes on failure", async () => {
    const d = deps();
    const answer = deferred<unknown>();
    d.invoke.mockReturnValueOnce(answer.promise);
    renderMyWork(root, view({ actions: [item("t3")] }), [], NOW, d);
    row("action:t3").querySelector<HTMLButtonElement>("button.tick")!.click();
    expect(row("action:t3").classList.contains("todo__row--done")).toBe(true);
    answer.reject("no such action item");
    await flush();
    expect(row("action:t3").classList.contains("todo__row--done")).toBe(false);
    expect(row("action:t3").querySelector<HTMLButtonElement>("button.tick")!.disabled).toBe(false);
    expect(d.toast).toHaveBeenCalledWith("no such action item");
  });

  it("keeps the overlay over a work event mid-command", async () => {
    const d = deps();
    const answer = deferred<unknown>();
    d.invoke.mockReturnValueOnce(answer.promise);
    renderMyWork(root, view({ actions: [item("t4")] }), [], NOW, d);
    row("action:t4").querySelector<HTMLButtonElement>("button.tick")!.click();
    // A fresh list in which the item is still open lands while the command runs.
    renderMyWork(root, view({ actions: [item("t4"), item("t5")] }), [], NOW + 1000, d);
    expect(row("action:t4").classList.contains("todo__row--done")).toBe(true);
    expect(row("action:t5").classList.contains("todo__row--done")).toBe(false);
    answer.resolve(item("t4", { closed: { ...closed, at: NOW } }));
    await flush();
  });

  it("keeps a ticked row done after the answer until a list shows it done", async () => {
    const d = deps();
    d.invoke.mockResolvedValueOnce(item("t8", { closed: { ...closed, at: NOW } }));
    renderMyWork(root, view({ actions: [item("t8")] }), [], NOW, d);
    row("action:t8").querySelector<HTMLButtonElement>("button.tick")!.click();
    await flush();
    // Answered, but the list (the phone's mirror, say) has not caught up.
    expect(row("action:t8").classList.contains("todo__row--done")).toBe(true);
    renderMyWork(root, view({ actions: [item("t8")] }), [], NOW + 1000, d);
    expect(row("action:t8").classList.contains("todo__row--done")).toBe(true);
    renderMyWork(root, view({ actions: [item("t8", { closed: { ...closed, at: NOW } })] }), [], NOW + 2000, d);
    expect(row("action:t8").classList.contains("todo__row--done")).toBe(true);
    // The overlay is gone: a later list that has it open again is followed.
    renderMyWork(root, view({ actions: [item("t8")] }), [], NOW + 3000, d);
    expect(row("action:t8").classList.contains("todo__row--done")).toBe(false);
  });

  it("follows the list again OVERLAY_HOLD_MS after an answer the list never shows", async () => {
    vi.useFakeTimers();
    try {
      const d = deps();
      d.invoke.mockResolvedValueOnce(item("t9", { closed: { ...closed, at: NOW } }));
      renderMyWork(root, view({ actions: [item("t9")] }), [], NOW, d);
      row("action:t9").querySelector<HTMLButtonElement>("button.tick")!.click();
      await vi.advanceTimersByTimeAsync(0);
      expect(row("action:t9").classList.contains("todo__row--done")).toBe(true);
      await vi.advanceTimersByTimeAsync(OVERLAY_HOLD_MS - 1);
      expect(row("action:t9").classList.contains("todo__row--done")).toBe(true);
      // Repainted at the deadline, with no list arriving.
      await vi.advanceTimersByTimeAsync(1);
      expect(row("action:t9").classList.contains("todo__row--done")).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("drops the overlay at once when an assistant desktop queued the change", async () => {
    const d = deps();
    renderMyWork(root, view({ actions: [item("t10")] }, { role: "assistant" }), [], NOW, d);
    row("action:t10").querySelector<HTMLButtonElement>("button.tick")!.click();
    expect(row("action:t10").classList.contains("todo__row--done")).toBe(true);
    await flush();
    expect(d.toast).toHaveBeenCalledWith(QUEUED);
    expect(row("action:t10").classList.contains("todo__row--done")).toBe(false);
  });

  it("deletes at once", async () => {
    const d = deps();
    const answer = deferred<unknown>();
    renderMyWork(root, view({ actions: [item("t6"), item("t7")] }), [], NOW, d);
    row("action:t6").querySelector<HTMLButtonElement>("[aria-label=Edit]")!.click();
    d.invoke.mockReturnValueOnce(answer.promise);
    row("action:t6").querySelector<HTMLButtonElement>("[data-action=todo-delete]")!.click();
    expect(d.invoke).toHaveBeenCalledWith("work_close", { id: "t6", how: "deleted" });
    expect(root.querySelector(`.todo__row[data-row="action:t6"]`)).toBeNull();
    expect(root.querySelector(`.todo__row[data-row="action:t7"]`)).not.toBeNull();
    answer.resolve(item("t6", { closed: { how: "deleted", by: { kind: "you" }, at: NOW } }));
    await flush();
    renderMyWork(root, view({ actions: [item("t6", { closed: { how: "deleted", by: { kind: "you" }, at: NOW } }), item("t7")] }), [], NOW, d);
    expect(root.querySelector(`.todo__row[data-row="action:t6"]`)).toBeNull();
  });
});
