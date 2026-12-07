import { projectName } from "./format";
import { harnessLabel } from "./harness";
import { iconElement } from "./icons";
import { TODO_TYPE, type TodoRow } from "./mywork-model";
import { thisComputer } from "./platform";
import type { Card } from "./types";

/**
 * What a search looks through on one card: the repository, the session
 * name, the agent (its label and its id) and the machine, with a local
 * session's machine read as "This Mac".
 */
function fields(card: Card): string[] {
  return [projectName(card.cwd), card.name, harnessLabel(card.harness), card.harness, card.machine || thisComputer()].map((f) => f.toLowerCase());
}

/**
 * True when every word of `query` appears, ignoring case, in one of the
 * card's fields, so "maya codex" finds the Codex sessions in maya. A blank
 * query matches every card.
 */
export function matchesSearch(card: Card, query: string): boolean {
  return matchesWords(fields(card), query);
}

/**
 * The same for a My Work To do row: its title, who or where it is from,
 * its detail, its link and its type ("Action item", "Review"…).
 */
export function matchesTodo(row: TodoRow, query: string): boolean {
  const haystack = [row.title, ...row.line, row.detail ?? "", row.link ?? "", TODO_TYPE[row.kind]].map((f) => f.toLowerCase());
  return matchesWords(haystack, query);
}

/** Every word of `query` in one of `haystack` (already lower case); a blank query matches. */
function matchesWords(haystack: string[], query: string): boolean {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return words.every((w) => haystack.some((f) => f.includes(w)));
}

export function filterCards(cards: Card[], query: string): Card[] {
  return query.trim() ? cards.filter((c) => matchesSearch(c, query)) : cards;
}

/** What the box offers to search on each tab it shows on. */
export const SEARCH_PLACEHOLDER = {
  sessions: { text: "Search repository, session, agent or machine", label: "Search sessions" },
  mywork: { text: "Search to-dos and sessions", label: "Search My Work" },
} as const;

/**
 * The search box over the Sessions board and My Work, one query for both,
 * built once so typing survives the repaints. `onChange` hears each edit;
 * Escape clears the box.
 */
export function makeSessionSearch(host: HTMLElement, onChange: (query: string) => void) {
  const field = document.createElement("label");
  field.className = "session-search__field";
  const input = document.createElement("input");
  input.type = "search";
  input.className = "session-search__input";
  input.placeholder = SEARCH_PLACEHOLDER.sessions.text;
  input.setAttribute("aria-label", SEARCH_PLACEHOLDER.sessions.label);
  input.spellcheck = false;
  input.autocomplete = "off";
  field.append(iconElement("search", 13), input);
  const count = document.createElement("span");
  count.className = "session-search__count";
  host.replaceChildren(field, count);

  input.addEventListener("input", () => onChange(input.value));
  input.addEventListener("keydown", (ev) => {
    if (ev.key !== "Escape" || !input.value) return;
    ev.preventDefault();
    input.value = "";
    onChange("");
  });

  return {
    query: () => input.value,
    focus: () => {
      input.focus();
      input.select();
    },
    /** Says what the tab on screen searches through. */
    setTab: (tab: keyof typeof SEARCH_PLACEHOLDER) => {
      input.placeholder = SEARCH_PLACEHOLDER[tab].text;
      input.setAttribute("aria-label", SEARCH_PLACEHOLDER[tab].label);
    },
    /** "3 of 12" while a search narrows the board; nothing otherwise. */
    setCount: (shown: number, total: number) => {
      count.textContent = input.value.trim() ? `${shown} of ${total}` : "";
    },
  };
}
