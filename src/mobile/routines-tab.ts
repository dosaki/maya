// The phone's Routines tab: when it shows, and what a tap on a routine's banner opens.

import type { NetworkStatus } from "./network";

/** What `pending_tap` hands back for a tapped routine banner (`alerts::ROUTINES_TAP`). */
export const ROUTINES_TAP = "maya:routines";

/** Routines are the main's: the tab shows while the phone is joined to one. */
export function routinesTabShown(s: NetworkStatus): boolean {
  return s.role === "assistant";
}
