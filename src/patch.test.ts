import { describe, expect, it, vi } from "vitest";
import { patchModal, renderModal } from "./modal";
import type { Card } from "./types";

const base: Card = { sessionId: "s", pid: 1, name: "eye-1", cwd: "/x/dev/eye", state: "working", stateSince: 0, snippet: "", awaiting: null, hasInbox: true, harness: "claude-code", pr: null, context: null };
const handlers = () => ({ onSend: vi.fn(), onTerminal: vi.fn(), onClose: vi.fn(), onPick: vi.fn(), onStop: vi.fn(), onSetOptions: vi.fn(), onCycleMode: vi.fn(), onOpenPr: vi.fn(), onRename: vi.fn(), onCommand: vi.fn(), onCompact: vi.fn(), onOpenLink: vi.fn() });

describe("patchModal title", () => {
  it("updates the name after a rename but leaves an edit in progress alone", () => {
    document.body.replaceChildren();
    const root = renderModal({ card: base, turns: [], status: null, draft: "" }, handlers());
    document.body.append(root);
    const renamed = renderModal({ card: { ...base, name: "new-name" }, turns: [], status: null, draft: "" }, handlers());
    patchModal(root, renamed);
    expect(root.querySelector(".modal__title")?.textContent).toBe("new-name");
    root.querySelector<HTMLElement>(".modal__title")!.click();
    const input = root.querySelector<HTMLInputElement>("input.modal__title-input")!;
    input.value = "half";
    patchModal(root, renderModal({ card: { ...base, name: "other" }, turns: [], status: null, draft: "" }, handlers()));
    expect(root.querySelector<HTMLInputElement>("input.modal__title-input")).toBe(input);
    expect(input.value).toBe("half");
  });
});

describe("patchModal", () => {
  it("keeps the composer node, its focus and text while history, badge and status change", () => {
    document.body.replaceChildren();
    const root = renderModal({ card: base, turns: [{ kind: "user", text: "old" }], status: null, draft: "" }, handlers());
    document.body.append(root);
    const ta = root.querySelector<HTMLTextAreaElement>("textarea")!;
    ta.focus();
    ta.value = "half typed";
    ta.setSelectionRange(4, 4);
    const model = root.querySelector<HTMLSelectElement>(".modal__tweaks select[name=model]")!;
    model.value = "opus";

    const fresh = renderModal(
      { card: { ...base, state: "awaiting", awaiting: { kind: "permission", detail: "Bash: rm", questions: [] } }, turns: [{ kind: "user", text: "old" }, { kind: "assistant", text: "new" }], status: { ok: true, text: "Delivered" }, draft: "" },
      handlers(),
    );
    patchModal(root, fresh);

    expect(root.querySelector("textarea")).toBe(ta);
    expect(document.activeElement).toBe(ta);
    // A half-chosen model in the tweaks row survives too.
    expect(root.querySelector<HTMLSelectElement>(".modal__tweaks select[name=model]")).toBe(model);
    expect(model.value).toBe("opus");
    expect(ta.value).toBe("half typed");
    expect(ta.selectionStart).toBe(4);
    expect([...root.querySelectorAll(".turn")].length).toBe(2);
    expect(root.querySelector(".modal__state")?.textContent).toBe("Awaiting Decision");
    expect(root.querySelector(".modal__banner")).not.toBeNull();
    expect(root.querySelector(".modal__status")?.textContent).toBe("Delivered");
  });

  // A swapped history rebuilt every turn: WebKit dropped the hover (a code
  // block's Copy button) and any text selection each time one arrived.
  it("keeps the history and the nodes of turns already shown when a turn arrives", () => {
    const first = [{ kind: "user" as const, text: "hi" }, { kind: "assistant" as const, text: "```\ncode\n```" }];
    const root = renderModal({ card: base, turns: first, status: null, draft: "" }, handlers());
    const hist = root.querySelector(".modal__history");
    const [user, reply] = root.querySelectorAll(".turn");
    const turns = [...first, { kind: "assistant" as const, text: "more" }];
    patchModal(root, renderModal({ card: base, turns, status: null, draft: "" }, handlers()));
    expect(root.querySelector(".modal__history")).toBe(hist);
    const now = root.querySelectorAll(".turn");
    expect(now[0]).toBe(user);
    expect(now[1]).toBe(reply);
    expect(now[2].textContent).toContain("more");
    expect(hist!.outerHTML).toBe(renderModal({ card: base, turns, status: null, draft: "" }, handlers()).querySelector(".modal__history")!.outerHTML);
  });

  it("keeps the turns still shown when the oldest one drops off the capped history", () => {
    const first = [{ kind: "user" as const, text: "a" }, { kind: "assistant" as const, text: "b" }, { kind: "user" as const, text: "c" }];
    const root = renderModal({ card: base, turns: first, status: null, draft: "" }, handlers());
    const [, b, c] = root.querySelectorAll(".turn");
    const turns = [...first.slice(1), { kind: "assistant" as const, text: "d" }];
    patchModal(root, renderModal({ card: base, turns, status: null, draft: "" }, handlers()));
    const now = root.querySelectorAll(".turn");
    expect(now[0]).toBe(b);
    expect(now[1]).toBe(c);
    expect(now[2].textContent).toContain("d");
  });

  it("removes the banner and status when the fresh render has none", () => {
    const root = renderModal({ card: { ...base, state: "awaiting", awaiting: { kind: "plan", detail: "x", questions: [] } }, turns: [], status: { ok: false, text: "e" }, draft: "" }, handlers());
    patchModal(root, renderModal({ card: base, turns: [], status: null, draft: "" }, handlers()));
    expect(root.querySelector(".modal__banner")).toBeNull();
    expect(root.querySelector(".modal__status")).toBeNull();
  });
});
