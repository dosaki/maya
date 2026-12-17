import { describe, expect, it } from "vitest";
import { actionPrompt, addressPrompt, buildTodo, openSession, startPreset, taskText, settled, TICK_HINT, withOverlay, type Overlay } from "./mywork-model";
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
const run = (id: number, since: string, over: Partial<DeploymentRun> = {}): DeploymentRun => ({
  repo: "acme/billing-api",
  runId: id,
  runNumber: id,
  workflow: "Deploy",
  branch: "main",
  sha: "abc",
  title: "fix: rotate",
  actor: "jane",
  url: `https://github.com/acme/billing-api/actions/runs/${id}`,
  since,
  wait: { kind: "approval", environments: [{ id: 1, name: "production" }] },
  ...over,
});
const view = (snap: Partial<WorkView["snapshot"]>): WorkView => ({
  snapshot: { actions: [], prs: [], deployments: [], recent: [], errors: [], deploymentsChecked: true, ...snap },
  mainTooOld: false,
  role: "main",
  canAnswerDeployments: true,
  notice: null,
});
const card = (sessionId: string, over: Partial<Card> = {}): Card =>
  ({ sessionId, pid: 1, name: "c", cwd: "/w", state: "idle", stateSince: 0, snippet: "", awaiting: null, hasInbox: false, harness: "claude-code", pr: null, context: null, ...over }) as Card;

describe("due rows", () => {
  it("puts due rows first, earliest due first", () => {
    const v = view({ actions: [item("new", { createdAt: NOW - 1000 }), item("late", { due: NOW - 60_000 }), item("early", { due: NOW - 2 * H }), item("soon", { due: NOW + H })] });
    const rows = buildTodo(v, [], NOW);
    expect(rows.map((r) => r.key)).toEqual(["action:early", "action:late", "action:new", "action:soon"]);
    expect(rows.map((r) => r.isDue)).toEqual([true, true, false, false]);
    expect(rows[3].due).toBe(NOW + H);
    expect(rows[2].due).toBeNull();
  });

  it("a done item is never due", () => {
    const rows = buildTodo(view({ actions: [item("a", { due: NOW - H, closed: { how: "done", by: { kind: "you" }, at: NOW - 1000 } })] }), [], NOW);
    expect(rows[0].isDue).toBe(false);
  });
});

describe("buildTodo", () => {
  it("orders_open_newest_first_then_done", () => {
    const rows = buildTodo(
      view({
        actions: [item("old", { createdAt: NOW - 5 * H }), item("new", { createdAt: NOW - 30 * 60_000 }), item("d1", { closed: { how: "done", by: { kind: "you" }, at: NOW - 3 * H } }), item("d2", { closed: { how: "done", by: { kind: "you" }, at: NOW - H } })],
        prs: [pr(1)],
        deployments: [run(9, new Date(NOW - 4 * H).toISOString())],
      }),
      [],
      NOW,
    );
    expect(rows.map((r) => r.key)).toEqual(["action:new", "https://github.com/acme/web/pull/1", "9", "action:old", "action:d2", "action:d1"]);
    expect(rows.map((r) => r.kind)).toEqual(["action", "review", "deployment", "action", "action", "action"]);
    expect(rows.map((r) => !!r.done)).toEqual([false, false, false, false, true, true]);
  });

  it("done_action_items_leave_after_a_day", () => {
    const rows = buildTodo(
      view({
        actions: [
          item("in", { closed: { how: "done", by: { kind: "you" }, at: NOW - 23 * H } }),
          item("out", { closed: { how: "done", by: { kind: "you" }, at: NOW - 25 * H } }),
          item("del", { closed: { how: "deleted", by: { kind: "you" }, at: NOW - H } }),
        ],
      }),
      [],
      NOW,
    );
    expect(rows.map((r) => r.actionId)).toEqual(["in"]);
    expect(rows[0].done).toEqual({ at: NOW - 23 * H, auto: false });
  });

  it("recent_rows_show_as_auto_done", () => {
    const rows = buildTodo(view({ recent: [{ kind: "review", key: "k1", title: "Old PR", line: "acme/web #3 · omar", why: "you approved", at: NOW - H }] }), [], NOW);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({ kind: "review", title: "Old PR", line: ["acme/web #3 · omar"], done: { at: NOW - H, why: "you approved", auto: true }, tickable: false });
  });

  it("only_action_items_are_tickable", () => {
    const rows = buildTodo(view({ actions: [item("a")], prs: [pr(1), pr(2, { reasons: ["assigned"], prReview: "approved" })], deployments: [run(9, new Date(NOW).toISOString())] }), [], NOW);
    const by = (k: string) => rows.find((r) => r.kind === k)!;
    expect(by("action").tickable).toBe(true);
    expect(by("action").tickHint).toBeUndefined();
    for (const k of ["review", "myPr", "deployment"] as const) {
      expect(by(k).tickable).toBe(false);
      expect(by(k).tickHint).toBe(TICK_HINT[k]);
    }
    expect(TICK_HINT).toEqual({ review: "Ticks itself when you submit your review", myPr: "Ticks itself when the PR is merged or closed", deployment: "Ticks itself when the deployment is answered" });
  });

  it("one_row_per_pr_review_wins", () => {
    const both = pr(5, { reasons: ["review", "assigned"], prReview: "approved" });
    expect(buildTodo(view({ prs: [both] }), [], NOW).map((r) => r.kind)).toEqual(["review"]);
    const reviewed = pr(5, { reasons: ["review", "assigned"], myReview: "commented", prReview: "changesRequested", prReviewers: ["zed"] });
    const rows = buildTodo(view({ prs: [reviewed] }), [], NOW);
    expect(rows.map((r) => r.kind)).toEqual(["myPr"]);
    expect(rows[0].review).toBe("changesRequested");
    expect(rows[0].line).toEqual(["acme/web #5 · from zed"]);
  });

  it("line_parts", () => {
    const rows = buildTodo(
      view({
        actions: [
          item("a", { createdBy: { kind: "agent", harness: "claude-code", label: "coral-sync" }, link: "https://coral.example.com/x?y=1" }),
          item("m", { createdBy: { kind: "maya" }, createdAt: NOW - 2 * H }),
          item("u", { createdBy: { kind: "agent", harness: "codex" }, createdAt: NOW - 3 * H }),
          item("y", { createdAt: NOW - 4 * H, link: "not a url" }),
        ],
        prs: [pr(88)],
        deployments: [run(9, new Date(NOW - 5 * H).toISOString())],
      }),
      [],
      NOW,
    );
    const line = (id: string) => rows.find((r) => r.actionId === id)!.line;
    expect(line("a")).toEqual(["Claude Code in coral-sync", "coral.example.com"]);
    expect(line("m")).toEqual(["Maya"]);
    expect(line("u")).toEqual(["Codex"]);
    expect(line("y")).toEqual(["You"]);
    expect(rows.find((r) => r.kind === "review")!.line).toEqual(["acme/web #88 · from omar"]);
    expect(rows.find((r) => r.kind === "deployment")!.title).toBe("fix: rotate to production");
    expect(buildTodo(view({ prs: [pr(6, { reasons: ["assigned"], prReview: "approved" })] }), [], NOW)[0].line).toEqual(["acme/web #6"]);
    expect(rows.find((r) => r.kind === "deployment")!.line).toEqual(["acme/billing-api · main · from jane"]);
  });

  it("a review row says who the PR is from", () => {
    const rows = buildTodo(view({ prs: [pr(12, { author: "alice" })] }), [], NOW);
    expect(rows[0].line).toEqual(["acme/web #12 · from alice"]);
  });

  it("a reviewed PR of yours says who reviewed it", () => {
    const mine = (prReviewers: string[]) => buildTodo(view({ prs: [pr(3, { reasons: ["assigned"], prReview: "approved", prReviewers })] }), [], NOW)[0].line;
    expect(mine(["bob", "carol"])).toEqual(["acme/web #3 · from bob, carol"]);
    expect(mine([])).toEqual(["acme/web #3"]);
  });

  it("a deployment row says who started the run", () => {
    const line = (actor: string) => buildTodo(view({ deployments: [run(9, new Date(NOW - H).toISOString(), { repo: "acme/web", actor })] }), [], NOW)[0].line;
    expect(line("dave")).toEqual(["acme/web · main · from dave"]);
    expect(line("")).toEqual(["acme/web · main"]);
    expect(line("  ")).toEqual(["acme/web · main"]);
  });
});

describe("openSession", () => {
  const src = { machine: "mac", dir: "/w/coral", harness: "claude-code" as const, session: "s1" };
  const row = (a: Partial<ActionItem>) => buildTodo(view({ actions: [item("a", a)] }), [], NOW)[0];

  it("open_session_cases", () => {
    const c = card("s1");
    const open = row({ source: src });
    expect(openSession(open, [card("zz"), c])).toEqual({ kind: "card", card: c });
    expect(openSession(open, [])).toEqual({ kind: "history", machine: "mac", dir: "/w/coral", harness: "claude-code", session: "s1" });
    expect(openSession(row({}), [c])).toBeNull();
    expect(openSession(row({ source: { ...src, session: null } }), [c])).toBeNull();
  });

  it("a_card_on_another_machine_does_not_match", () => {
    const other = card("s1", { machine: "laptop" });
    expect(openSession(row({ source: src }), [other])?.kind).toBe("history");
    expect(openSession(row({ source: src }), [card("s1", { machine: "mac" })])?.kind).toBe("card");
  });

  it("your_pr_row_matches_a_card_by_its_pr", () => {
    const mine = pr(7, { reasons: ["assigned"], prReview: "approved" });
    const r = buildTodo(view({ prs: [mine] }), [], NOW)[0];
    const c = card("s2", { pr: { number: 7, url: mine.url, state: "open" } });
    expect(openSession(r, [card("s3"), c])).toEqual({ kind: "card", card: c });
    expect(openSession(r, [card("s3")])).toBeNull();
    const gone = buildTodo(view({ recent: [{ kind: "myPr", key: mine.url, title: "t", line: "l", why: "merged", at: NOW - H }] }), [], NOW)[0];
    expect(openSession(gone, [card("s3")])).toBeNull();
    expect(openSession(gone, [card("s3"), c])).toEqual({ kind: "card", card: c });
    const rev = buildTodo(view({ prs: [pr(8)] }), [], NOW)[0];
    expect(openSession(rev, [card("s2", { pr: { number: 8, url: rev.link!, state: "open" } })])).toBeNull();
  });
});

describe("actionPrompt", () => {
  const full = item("a1", { title: "  Rotate the token ", detail: "It expires Friday", link: "https://x/1" });

  it("asks an agent to do the item and tick it off, by the built-in prompt", () => {
    expect(actionPrompt(full, "")).toBe(
      "Work on this item from my to-do list.\n\nTask: Rotate the token\nDetails: It expires Friday\nLink: https://x/1\n\n" +
        'Look into it, make the change, and check that it works. When it is done, mark it done with Maya\'s complete_action_item tool (id "a1").',
    );
    expect(actionPrompt(full, "  ")).toBe(actionPrompt(full, ""));
  });

  it("leaves out a line whose placeholders are all blank", () => {
    const bare = item("b2", { title: "Rotate the token", detail: "  ", link: null });
    expect(actionPrompt(bare, "")).toBe(
      "Work on this item from my to-do list.\n\nTask: Rotate the token\n\n" +
        'Look into it, make the change, and check that it works. When it is done, mark it done with Maya\'s complete_action_item tool (id "b2").',
    );
    expect(actionPrompt(bare, "Do {title}\nSee {detail} and {link}\nThanks")).toBe("Do Rotate the token\nThanks");
  });

  it("fills a template from Settings in one pass", () => {
    const tricky = item("c3", { title: "Use {link} here", link: "https://x/2" });
    expect(actionPrompt(tricky, "/fix {title} ({link}) #{id} {other}")).toBe("/fix Use {link} here (https://x/2) #c3 {other}");
  });

  it("adds the item to a template that names none of title, detail and link", () => {
    expect(actionPrompt(full, "/do-it")).toBe("/do-it\n\nRotate the token\n\nIt expires Friday\n\nhttps://x/1");
  });
});

describe("startPreset", () => {
  it("writes the item as a prompt and says where it came from", () => {
    const full = item("a", { title: "Rotate the token", detail: "It expires Friday", source: { machine: "Laptop", dir: "/d/maya", harness: "claude-code", session: "s1" } });
    expect(startPreset(full, "/fix {title}")).toEqual({ prompt: "/fix Rotate the token", machine: "Laptop", path: "/d/maya" });
    expect(startPreset(item("b", { source: null }))).toEqual({ prompt: actionPrompt(item("b"), ""), machine: null, path: null });
  });
});

describe("addressPrompt", () => {
  it("asks the session to address the review on the PR", () => {
    expect(addressPrompt(pr(3))).toBe("Address the review on https://github.com/acme/web/pull/3.");
  });
});

describe("taskText", () => {
  it("is an action item's prompt, or what a PR asks for with its repo, number, title and address", () => {
    const a = item("a", { title: "Rotate the token", detail: "It expires Friday", link: "https://x/1" });
    // The item itself, not the prompt an agent gets: what Maya's brain matches sessions against.
    expect(taskText({ kind: "action", item: a })).toBe("Rotate the token\n\nIt expires Friday\n\nhttps://x/1");
    const p = pr(3, { title: "Fix login" });
    expect(taskText({ kind: "review", pr: p })).toBe("review acme/web #3: Fix login (https://github.com/acme/web/pull/3)");
    expect(taskText({ kind: "myPr", pr: p })).toBe("address the review on acme/web #3: Fix login (https://github.com/acme/web/pull/3)");
  });
});

describe("withOverlay", () => {
  const v = view({ actions: [item("a"), item("b", { closed: { how: "done", by: { kind: "maya" }, at: NOW - H } }), item("c")], prs: [pr(1)] });

  it("done closes only the named item, as you, now", () => {
    const out = withOverlay(v, new Map([["a", "done"]]) as Overlay, NOW);
    expect(out.snapshot.actions[0].closed).toEqual({ how: "done", by: { kind: "you" }, at: NOW });
    expect(out.snapshot.actions.slice(1)).toEqual(v.snapshot.actions.slice(1));
    expect(out.snapshot.prs).toEqual(v.snapshot.prs);
  });

  it("open reopens only the named item", () => {
    const out = withOverlay(v, new Map([["b", "open"]]) as Overlay, NOW);
    expect(out.snapshot.actions[1].closed).toBeNull();
    expect(out.snapshot.actions[0]).toEqual(v.snapshot.actions[0]);
    expect(out.snapshot.actions[2]).toEqual(v.snapshot.actions[2]);
    expect(buildTodo(out, [], NOW).find((r) => r.key === "action:b")?.done).toBeNull();
  });

  it("deleted takes only the named item off the list", () => {
    const out = withOverlay(v, new Map([["c", "deleted"]]) as Overlay, NOW);
    expect(out.snapshot.actions[2].closed).toEqual({ how: "deleted", by: { kind: "you" }, at: NOW });
    expect(out.snapshot.actions.slice(0, 2)).toEqual(v.snapshot.actions.slice(0, 2));
    expect(buildTodo(out, [], NOW).map((r) => r.key)).not.toContain("action:c");
  });

  it("an empty overlay leaves the view as it is", () => {
    expect(withOverlay(v, new Map(), NOW)).toEqual(v);
  });

  it("does not change the view it is given", () => {
    const before = structuredClone(v);
    withOverlay(v, new Map([["a", "done"], ["b", "open"]]) as Overlay, NOW);
    expect(v).toEqual(before);
  });
});

describe("settled", () => {
  const v = view({ actions: [item("open"), item("done", { closed: { how: "done", by: { kind: "you" }, at: NOW } }), item("del", { closed: { how: "deleted", by: { kind: "you" }, at: NOW } })] });

  it("done when the view has the item done", () => {
    expect(settled(v, "done", "done")).toBe(true);
    expect(settled(v, "open", "done")).toBe(false);
    expect(settled(v, "del", "done")).toBe(false);
    expect(settled(v, "missing", "done")).toBe(false);
  });

  it("open when the view has the item open", () => {
    expect(settled(v, "open", "open")).toBe(true);
    expect(settled(v, "done", "open")).toBe(false);
    expect(settled(v, "missing", "open")).toBe(false);
  });

  it("deleted when the view has the item deleted, or has it no more", () => {
    expect(settled(v, "del", "deleted")).toBe(true);
    expect(settled(v, "missing", "deleted")).toBe(true);
    expect(settled(v, "open", "deleted")).toBe(false);
    expect(settled(v, "done", "deleted")).toBe(false);
  });
});
