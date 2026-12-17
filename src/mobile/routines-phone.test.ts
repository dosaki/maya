import { describe, expect, it } from "vitest";
import { ROUTINES_TAP, routinesTabShown } from "./routines-tab";
import type { NetworkStatus } from "./network";

describe("the phone's Routines glue", () => {
  it("names the tap of a routine's notification as the hub does", () => {
    expect(ROUTINES_TAP).toBe("maya:routines");
  });

  it("shows the Routines tab while the phone is joined to a main", () => {
    const status = (role: NetworkStatus["role"]): NetworkStatus => ({ role, code: null, assistants: [], assistant: { connected: false, mainName: "desk", error: null, mirror: null }, mainError: null });
    expect(routinesTabShown(status("assistant"))).toBe(true);
    expect(routinesTabShown(status("off"))).toBe(false);
  });
});
