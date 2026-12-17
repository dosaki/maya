/** Due times: unix milliseconds, shown and typed in local time. */

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

const two = (n: number) => String(n).padStart(2, "0");
const clock = (d: Date) => `${two(d.getHours())}:${two(d.getMinutes())}`;
const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();

/** "today 15:00", "tomorrow 15:00", else "Fri 18 Dec 15:00", in local time. */
export function dueLabel(due: number, now: number): string {
  const d = new Date(due);
  const n = new Date(now);
  if (day(d) === day(n)) return `today ${clock(d)}`;
  if (day(d) === day(new Date(n.getFullYear(), n.getMonth(), n.getDate() + 1))) return `tomorrow ${clock(d)}`;
  return `${DAYS[d.getDay()]} ${d.getDate()} ${MONTHS[d.getMonth()]} ${clock(d)}`;
}

export type SnoozeKey = "15m" | "1h" | "tomorrow";

/** Where Snooze can move a due item: 15 min, 1 h, or 09:00 the next local day. */
export function snoozeChoices(now: number): { key: SnoozeKey; label: string; due: number }[] {
  const n = new Date(now);
  return [
    { key: "15m", label: "15 min", due: now + 15 * 60_000 },
    { key: "1h", label: "1 h", due: now + 3_600_000 },
    { key: "tomorrow", label: "Tomorrow 09:00", due: new Date(n.getFullYear(), n.getMonth(), n.getDate() + 1, 9, 0).getTime() },
  ];
}

/** `ms` as an `<input type="datetime-local">` value, in local time. */
export function toInputValue(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${clock(d)}`;
}

/** An `<input type="datetime-local">` value as ms; null when empty or not a time. */
export function fromInputValue(s: string): number | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(s.trim());
  if (!m) return null;
  const [y, mo, d, h, mi] = m.slice(1).map(Number);
  const t = new Date(y, mo - 1, d, h, mi).getTime();
  return Number.isFinite(t) ? t : null;
}
