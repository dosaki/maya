/**
 * Repaints only the tab on screen. Every session update used to rebuild
 * every tab, the hidden ones too, which with dozens of sessions kept the
 * page busy about once a second. A hidden pane is marked out of date
 * instead, and painted once when it is shown.
 */
export function makePanes<T extends string>(current: () => T | null, panes: Partial<Record<T, () => void>>) {
  // Every pane starts out of date: none has been painted yet.
  const stale = new Set<T>(Object.keys(panes) as T[]);
  return {
    /** Paints `tab` now when it is on screen; otherwise when it is next shown. */
    paint(tab: T): void {
      const paint = panes[tab];
      if (!paint) return;
      if (current() !== tab) {
        stale.add(tab);
        return;
      }
      stale.delete(tab);
      paint();
    },
    /** `tab` has just come on screen: paints it if it missed an update. */
    shown(tab: T): void {
      if (stale.delete(tab)) panes[tab]?.();
    },
  };
}
