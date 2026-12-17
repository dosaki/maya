import { describe, expect, it, vi } from "vitest";
import { renderBoard } from "./board";
import type { TodoRow } from "./mywork-model";
import { filterCards, makeSessionSearch, matchesSearch, matchesTodo } from "./search";
import type { Card } from "./types";

function card(over: Partial<Card>): Card {
  return {
    sessionId: "s",
    pid: 1,
    name: "fix the login",
    cwd: "/Users/x/dev/maya",
    state: "idle",
    stateSince: 0,
    snippet: "",
    awaiting: null,
    hasInbox: true,
    harness: "claude-code",
    pr: null,
    context: null,
    ...over,
  };
}

describe("matchesSearch", () => {
  it("finds the repository, session name, agent and machine, ignoring case", () => {
    const c = card({ machine: "Gnowee" });
    expect(matchesSearch(c, "MAYA")).toBe(true);
    expect(matchesSearch(c, "login")).toBe(true);
    expect(matchesSearch(c, "claude")).toBe(true);
    expect(matchesSearch(c, "claude-code")).toBe(true);
    expect(matchesSearch(c, "gnow")).toBe(true);
    expect(matchesSearch(c, "codex")).toBe(false);
  });

  it("does not search the rest of the path", () => {
    expect(matchesSearch(card({}), "Users")).toBe(false);
  });

  it("reads a local session's machine as this computer", () => {
    expect(matchesSearch(card({}), "this")).toBe(true);
    expect(matchesSearch(card({ machine: "Gnowee" }), "this")).toBe(false);
  });

  it("needs every word, each in any field", () => {
    const c = card({ harness: "codex" });
    expect(matchesSearch(c, "maya codex")).toBe(true);
    expect(matchesSearch(c, "  maya   login ")).toBe(true);
    expect(matchesSearch(c, "maya claude")).toBe(false);
  });

  it("matches everything on a blank query", () => {
    const cards = [card({ sessionId: "a" }), card({ sessionId: "b", cwd: "/x/eye" })];
    expect(filterCards(cards, "  ")).toBe(cards);
    expect(filterCards(cards, "eye").map((c) => c.sessionId)).toEqual(["b"]);
  });
});

describe("makeSessionSearch", () => {
  it("says what the tab on screen searches, keeping what was typed", () => {
    const host = document.createElement("div");
    const search = makeSessionSearch(host, vi.fn());
    const input = host.querySelector<HTMLInputElement>("input")!;
    input.value = "maya";
    search.setTab("mywork");
    expect(input.placeholder).toBe("Search to-dos and sessions");
    expect(input.getAttribute("aria-label")).toBe("Search My Work");
    expect(search.query()).toBe("maya");
    search.setTab("sessions");
    expect(input.placeholder).toBe("Search repository, session, agent or machine");
    expect(input.getAttribute("aria-label")).toBe("Search sessions");
  });

  it("reports each edit, clears on Escape, and counts only while searching", () => {
    const host = document.createElement("div");
    const onChange = vi.fn();
    const search = makeSessionSearch(host, onChange);
    const input = host.querySelector<HTMLInputElement>("input")!;
    expect(input.getAttribute("aria-label")).toBe("Search sessions");
    expect(host.querySelector("svg.icon-search")).not.toBeNull();

    search.setCount(5, 5);
    expect(host.querySelector(".session-search__count")!.textContent).toBe("");
    input.value = "maya";
    input.dispatchEvent(new Event("input"));
    expect(onChange).toHaveBeenLastCalledWith("maya");
    expect(search.query()).toBe("maya");
    search.setCount(2, 5);
    expect(host.querySelector(".session-search__count")!.textContent).toBe("2 of 5");

    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(input.value).toBe("");
    expect(onChange).toHaveBeenLastCalledWith("");
  });
});

describe("renderBoard empty text", () => {
  it("says Nothing here by default and the given text while searching", () => {
    expect(renderBoard([], 0).querySelector(".column__empty")!.textContent).toBe("Nothing here");
    expect(renderBoard([], 0, undefined, "No matches").querySelector(".column__empty")!.textContent).toBe("No matches");
  });
});

describe("matchesTodo", () => {
  const base: TodoRow = { key: "action:a", kind: "action", title: "Rotate the staging token", line: ["Codex in maya", "github.com"], age: 0, done: null, tickable: true, due: null, isDue: false, detail: "It leaks in CI logs", link: "https://github.com/acme/web/issues/12" };

  it("finds the title, who or where it is from, its detail, its link and its type", () => {
    for (const q of ["staging", "CODEX", "maya", "leaks", "issues/12", "action item", "rotate codex"]) expect(matchesTodo(base, q)).toBe(true);
    expect(matchesTodo(base, "rotate billing")).toBe(false);
    expect(matchesTodo(base, "  ")).toBe(true);
  });

  it("finds a PR row by repository and number, and a deployment by repository and branch", () => {
    const pr = { ...base, kind: "review" as const, title: "Fix login", line: ["acme/web #3 · from omar"], detail: undefined, link: "https://github.com/acme/web/pull/3" };
    expect(matchesTodo(pr, "acme/web #3")).toBe(true);
    expect(matchesTodo(pr, "review omar")).toBe(true);
    const dep = { ...base, kind: "deployment" as const, title: "Release 2.14.0 to production", line: ["acme/billing-api · main · from jane"], detail: undefined };
    expect(matchesTodo(dep, "billing deployment")).toBe(true);
  });
});
