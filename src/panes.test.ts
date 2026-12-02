import { describe, expect, it, vi } from "vitest";
import { makePanes } from "./panes";

describe("makePanes", () => {
  it("paints the pane on screen at once", () => {
    const board = vi.fn();
    const panes = makePanes<"sessions" | "mywork">(() => "sessions", { sessions: board });
    panes.paint("sessions");
    expect(board).toHaveBeenCalledTimes(1);
  });

  it("leaves a hidden pane alone, then paints it once when it is shown", () => {
    let current: "sessions" | "mywork" = "sessions";
    const mywork = vi.fn();
    const panes = makePanes<"sessions" | "mywork">(() => current, { mywork });
    panes.paint("mywork");
    panes.paint("mywork");
    expect(mywork).not.toHaveBeenCalled();
    current = "mywork";
    panes.shown("mywork");
    expect(mywork).toHaveBeenCalledTimes(1);
    // Nothing changed since: showing it again keeps what is there.
    current = "sessions";
    current = "mywork";
    panes.shown("mywork");
    expect(mywork).toHaveBeenCalledTimes(1);
  });

  it("paints a pane that was never painted when it is first shown", () => {
    const reviews = vi.fn();
    const panes = makePanes<"sessions" | "reviews">(() => "reviews", { reviews });
    panes.shown("reviews");
    expect(reviews).toHaveBeenCalledTimes(1);
  });

  it("ignores a tab with no pane", () => {
    const panes = makePanes<"sessions" | "settings">(() => "settings", { sessions: vi.fn() });
    expect(() => {
      panes.paint("settings");
      panes.shown("settings");
    }).not.toThrow();
  });
});
