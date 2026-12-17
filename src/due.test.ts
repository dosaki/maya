import { describe, expect, it } from "vitest";
import { dueLabel, fromInputValue, snoozeChoices, toInputValue } from "./due";

const at = (d: number, h: number, m = 0, mon = 11, y = 2026) => new Date(y, mon, d, h, m).getTime();

describe("due times", () => {
  it("labels today, tomorrow and later", () => {
    const now = at(17, 10);
    expect(dueLabel(at(17, 15), now)).toBe("today 15:00");
    expect(dueLabel(at(18, 9, 5), now)).toBe("tomorrow 09:05");
    expect(dueLabel(at(19, 15), now)).toBe("Sat 19 Dec 15:00");
    expect(dueLabel(at(16, 8), now)).toBe("Wed 16 Dec 08:00");
  });

  it("offers 15 min, 1 h and tomorrow at 09:00", () => {
    const now = at(17, 10, 30);
    expect(snoozeChoices(now)).toEqual([
      { key: "15m", label: "15 min", due: now + 15 * 60_000 },
      { key: "1h", label: "1 h", due: now + 3_600_000 },
      { key: "tomorrow", label: "Tomorrow 09:00", due: at(18, 9) },
    ]);
    // Across a month end.
    expect(snoozeChoices(at(31, 23))[2].due).toBe(at(1, 9, 0, 0, 2027));
  });

  it("converts to and from a datetime-local value", () => {
    expect(toInputValue(at(18, 15, 5))).toBe("2026-12-18T15:05");
    expect(fromInputValue("2026-12-18T15:05")).toBe(at(18, 15, 5));
    expect(fromInputValue("")).toBeNull();
    expect(fromInputValue("nonsense")).toBeNull();
  });
});
