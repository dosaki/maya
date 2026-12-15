import { describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import { makeUpdates, type UpdateInfo } from "./update";

const info: UpdateInfo = { version: "0.19.0", download: "https://github.com/dosaki/maya/releases/tag/v0.19.0" };

describe("the update bar's Update button while it waits", () => {
  it("is named and shows the spinner 150 ms in, also after a repaint", async () => {
    document.body.innerHTML = '<div id="update-bar" hidden></div>';
    let finish: (w: string[]) => void = () => undefined;
    invoke.mockImplementation((cmd: string) => {
      if (cmd === "update_kind") return Promise.resolve("self");
      if (cmd === "update_check") return Promise.resolve(info);
      if (cmd === "native_working") return new Promise<string[]>((r) => { finish = r; });
      return Promise.resolve();
    });
    const u = makeUpdates();
    await u.init();
    await new Promise((r) => setTimeout(r, 0));
    const go = () => document.querySelector<HTMLButtonElement>("#update-bar [data-update=go]")!;
    expect(go().getAttribute("data-pending")).toBe("update-go");
    vi.useFakeTimers();
    try {
      go().click();
      await vi.advanceTimersByTimeAsync(150);
      expect(go().classList.contains("is-pending")).toBe(true);
      await u.check(true);
      expect(go().classList.contains("is-pending")).toBe(true);
      finish([]);
      await vi.advanceTimersByTimeAsync(400);
    } finally {
      vi.useRealTimers();
    }
  });
});
