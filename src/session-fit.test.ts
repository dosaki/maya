import { describe, expect, it } from "vitest";
import { candidateOf, fitSessions, needsCheck, projectOf, sendable, sessionLabel } from "./session-fit";
import type { ActionSource, Card, ReviewPr } from "./types";

const card = (sessionId: string, over: Partial<Card> = {}): Card =>
  ({ sessionId, pid: 1, name: "c", cwd: "/d/other", state: "idle", stateSince: 0, snippet: "", awaiting: null, hasInbox: false, harness: "claude-code", pr: null, context: null, ...over }) as Card;
const pr = (n: number, over: Partial<ReviewPr> = {}): ReviewPr =>
  ({ number: n, forge: "github", repo: "acme/web", title: "t", author: "o", url: `https://github.com/acme/web/pull/${n}`, isDraft: false, updatedAt: "", reasons: ["review"], myReview: null, prReview: null, prReviewers: [], ...over }) as ReviewPr;
const src = (over: Partial<ActionSource> = {}): ActionSource => ({ machine: "", dir: "/d/maya", harness: "claude-code", session: "s1", ...over });
const ids = (cs: Card[]) => cs.map((c) => c.sessionId);

describe("projectOf", () => {
  it("names_the_project_folder", () => {
    expect(projectOf("/d/maya")).toBe("maya");
    expect(projectOf("/d/maya/.worktrees/fix")).toBe("maya");
    expect(projectOf("/d/maya/.claude/worktrees/fix")).toBe("maya");
    expect(projectOf("C:\\d\\maya")).toBe("maya");
  });
});

describe("sendable", () => {
  it("follows_the_state", () => {
    expect(sendable(card("a", { state: "awaiting" }))).toEqual({ enabled: false, preselect: false, hint: "Answer its question first" });
    expect(sendable(card("a", { state: "working" }))).toEqual({ enabled: true, preselect: true, hint: "Gets this when it finishes its current step" });
    expect(sendable(card("a", { state: "working", harness: "codex" }))).toEqual({ enabled: true, preselect: false, hint: "" });
    expect(sendable(card("a", { state: "idle" }))).toEqual({ enabled: true, preselect: true, hint: "" });
    expect(sendable(card("a", { state: "completed" }))).toEqual({ enabled: true, preselect: true, hint: "" });
  });
});

describe("sessionLabel", () => {
  it("joins_name_state_machine_and_pr", () => {
    expect(sessionLabel(card("a", { name: "maya-fix", pr: { number: 110, url: "u", state: "open" } }))).toBe("maya-fix · idle · PR #110");
    expect(sessionLabel(card("a", { name: "docs", state: "working", machine: "laptop" }))).toBe("docs · working · laptop");
    expect(sessionLabel(card("a", { state: "awaiting" }))).toContain("awaiting a decision");
  });
});

describe("fitSessions", () => {
  it("leaves_out_brain_sessions", () => {
    const f = fitSessions({ kind: "action", source: null, link: null }, [card("a", { brain: true }), card("b")]);
    expect(ids(f.sessions)).toEqual(["b"]);
  });

  it("action_source_beats_linked_pr", () => {
    const link = "https://github.com/acme/web/pull/3";
    const f = fitSessions({ kind: "action", source: src(), link }, [card("p", { pr: { number: 3, url: link, state: "open" } }), card("s1")]);
    expect(f.picked?.sessionId).toBe("s1");
    expect(ids(f.sessions)).toEqual(["s1", "p"]);
    expect(f.matched).toBe(true);
  });

  it("source_needs_a_matching_machine", () => {
    const f = fitSessions({ kind: "action", source: src({ machine: "laptop" }), link: null }, [card("s1", { machine: "desk" })]);
    expect(f.matched).toBe(false);
    const g = fitSessions({ kind: "action", source: src({ machine: "" }), link: null }, [card("s1", { machine: "desk" })]);
    expect(g.picked?.sessionId).toBe("s1");
  });

  it("linked_pr_beats_same_project", () => {
    const link = "https://github.com/acme/web/pull/3";
    const f = fitSessions({ kind: "action", source: src({ session: "gone" }), link }, [card("m", { cwd: "/d/maya" }), card("p", { pr: { number: 3, url: link, state: "open" } })]);
    expect(f.picked?.sessionId).toBe("p");
  });

  it("same_project_takes_a_local_session_as_this_mayas", () => {
    const local = card("l", { cwd: "/d/maya" });
    const fromLaptop = { kind: "action", source: src({ machine: "Laptop", session: "gone" }), link: null, here: "Mac" } as const;
    expect(fitSessions(fromLaptop, [local]).matched).toBe(false);
    const withLaptop = fitSessions(fromLaptop, [local, card("r", { cwd: "/d/maya", machine: "Laptop" })]);
    expect(withLaptop.picked?.sessionId).toBe("r");
    expect(withLaptop.tied).toHaveLength(1);
    const fromMac = fitSessions({ ...fromLaptop, source: src({ machine: "Mac", session: "gone" }) }, [local]);
    expect(fromMac.picked?.sessionId).toBe("l");
    // This Maya's name not known yet (or the phone): a local session still passes.
    expect(fitSessions({ ...fromLaptop, here: null }, [local]).picked?.sessionId).toBe("l");
  });

  it("same_project_prefers_idle_over_working", () => {
    const f = fitSessions({ kind: "action", source: src({ session: "gone" }), link: null }, [
      card("w", { cwd: "/d/maya", state: "working", stateSince: 9 }),
      card("i", { cwd: "/d/maya/.worktrees/x", stateSince: 1 }),
    ]);
    expect(f.picked?.sessionId).toBe("i");
    expect(f.tied).toHaveLength(1);
  });

  it("an_awaiting_source_is_listed_but_the_next_rule_decides", () => {
    const f = fitSessions({ kind: "action", source: src(), link: null }, [card("s1", { state: "awaiting", cwd: "/d/maya" }), card("i", { cwd: "/d/maya" })]);
    expect(f.picked?.sessionId).toBe("i");
    expect(ids(f.sessions)).toContain("s1");
  });

  it("two_idle_in_the_project_tie", () => {
    const f = fitSessions({ kind: "action", source: src({ session: "gone" }), link: null }, [card("a", { cwd: "/d/maya", stateSince: 1 }), card("b", { cwd: "/d/maya", stateSince: 5 })]);
    expect(ids(f.tied)).toEqual(["b", "a"]);
    expect(f.picked?.sessionId).toBe("b");
    expect(needsCheck(f)).toBe(true);
  });

  it("review_uses_the_related_session_first", () => {
    const f = fitSessions({ kind: "review", pr: pr(7), clonesDir: null }, [card("w", { cwd: "/d/web" }), card("r", { name: "review web #7", state: "working" })]);
    expect(f.picked?.sessionId).toBe("r");
  });

  it("review_falls_back_to_an_idle_session_in_the_repo", () => {
    const f = fitSessions({ kind: "review", pr: pr(7), clonesDir: null }, [card("w", { cwd: "/d/web" }), card("x", { cwd: "/d/maya" })]);
    expect(f.picked?.sessionId).toBe("w");
  });

  it("review_with_no_match", () => {
    const none = fitSessions({ kind: "review", pr: pr(7), clonesDir: null }, []);
    expect(none.matched).toBe(false);
    expect(none.picked).toBeNull();
    expect(needsCheck(none)).toBe(false);
    const other = fitSessions({ kind: "review", pr: pr(7), clonesDir: null }, [card("x", { cwd: "/d/maya" })]);
    expect(other.picked).toBeNull();
    expect(needsCheck(other)).toBe(true);
  });

  it("a_working_session_in_the_repo_is_not_a_match", () => {
    const w = card("w", { cwd: "/d/web", state: "working" });
    for (const task of [{ kind: "review", pr: pr(7), clonesDir: null }, { kind: "myPr", pr: pr(7) }] as const) {
      const f = fitSessions(task, [w]);
      expect(f.picked).toBeNull();
      expect(f.matched).toBe(false);
      expect(needsCheck(f)).toBe(true);
    }
  });

  it("an_awaiting_only_match_is_not_matched", () => {
    const task = { kind: "action", source: src(), link: null } as const;
    const aw = card("s1", { state: "awaiting", cwd: "/d/elsewhere" });
    const f = fitSessions(task, [aw, card("o", { cwd: "/d/other" })]);
    expect(f.picked).toBeNull();
    expect(f.matched).toBe(false);
    expect(needsCheck(f)).toBe(true);
    expect(f.sessions[0].sessionId).toBe("s1");
    expect(needsCheck(fitSessions(task, [aw]))).toBe(false);
  });

  it("my_pr_matches_by_url_then_repo", () => {
    const p = pr(4);
    const byUrl = fitSessions({ kind: "myPr", pr: p }, [card("w", { cwd: "/d/web" }), card("u", { pr: { number: 4, url: p.url, state: "open" } })]);
    expect(byUrl.picked?.sessionId).toBe("u");
    const byRepo = fitSessions({ kind: "myPr", pr: p }, [card("w", { cwd: "/d/web" })]);
    expect(byRepo.picked?.sessionId).toBe("w");
  });
});

describe("candidateOf", () => {
  it("cuts_the_snippet", () => {
    const c = candidateOf(card("a", { name: "n", cwd: "/d/maya", branch: "b", snippet: "x".repeat(300), pr: { number: 1, url: "u", state: "open" } }));
    expect(c).toEqual({ id: "a", name: "n", folder: "/d/maya", branch: "b", pr: "u", state: "idle", snippet: "x".repeat(200) });
    expect(candidateOf(card("a")).branch).toBeNull();
  });
});
