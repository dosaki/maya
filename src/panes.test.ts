import { describe, expect, it, vi } from "vitest";
import { coveredBy, makePanes, repaintWhenUncovered } from "./panes";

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

describe("panes under a session window", () => {
  it("are not painted while covered, and the one on screen is painted once when uncovered", () => {
    let covered = true;
    const board = vi.fn();
    const mywork = vi.fn();
    const panes = makePanes<"sessions" | "mywork">(() => "sessions", { sessions: board, mywork }, () => covered);
    panes.paint("sessions");
    panes.paint("sessions");
    panes.shown("sessions");
    expect(board).not.toHaveBeenCalled();
    covered = false;
    panes.uncovered();
    expect(board).toHaveBeenCalledTimes(1);
    // Nothing missed since: uncovering again paints nothing.
    panes.uncovered();
    expect(board).toHaveBeenCalledTimes(1);
    // A hidden tab still waits until it is shown.
    expect(mywork).not.toHaveBeenCalled();
  });

  it("repaint once a session window closes or the page is shown again", () => {
    let hidden = true;
    Object.defineProperty(document, "hidden", { get: () => hidden, configurable: true });
    let windowOpen = true;
    let closed: (() => void) | null = null;
    const board = vi.fn();
    const panes = makePanes<"sessions">(() => "sessions", { sessions: board }, coveredBy(() => windowOpen));
    repaintWhenUncovered(panes, (cb) => (closed = cb));
    panes.paint("sessions");
    hidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(board).not.toHaveBeenCalled();
    windowOpen = false;
    closed!();
    expect(board).toHaveBeenCalledTimes(1);
    panes.paint("sessions");
    expect(board).toHaveBeenCalledTimes(2);
    hidden = true;
    panes.paint("sessions");
    expect(board).toHaveBeenCalledTimes(2);
    hidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(board).toHaveBeenCalledTimes(3);
    delete (document as { hidden?: boolean }).hidden;
  });

  it("repaint on focus too, for a page shown again without saying so", () => {
    let hidden = true;
    Object.defineProperty(document, "hidden", { get: () => hidden, configurable: true });
    const board = vi.fn();
    const panes = makePanes<"sessions">(() => "sessions", { sessions: board }, coveredBy(() => false));
    repaintWhenUncovered(panes, () => undefined);
    panes.paint("sessions");
    window.dispatchEvent(new Event("focus"));
    expect(board).not.toHaveBeenCalled();
    // Shown again, with no visibilitychange.
    hidden = false;
    window.dispatchEvent(new Event("focus"));
    expect(board).toHaveBeenCalledTimes(1);
    // Nothing missed since: a pageshow after it paints nothing.
    window.dispatchEvent(new Event("pageshow"));
    expect(board).toHaveBeenCalledTimes(1);
    hidden = true;
    panes.paint("sessions");
    hidden = false;
    window.dispatchEvent(new Event("pageshow"));
    expect(board).toHaveBeenCalledTimes(2);
    delete (document as { hidden?: boolean }).hidden;
  });
});
