/**
 * Repaints only the tab on screen. Every session update used to rebuild
 * every tab, the hidden ones too, which with dozens of sessions kept the
 * page busy about once a second. A hidden pane is marked out of date
 * instead, and painted once when it is shown. While `covered` says
 * nothing of the panes can be seen (a session window over them, the page
 * hidden), the tab on screen waits too, until `uncovered`.
 */
export function makePanes<T extends string>(current: () => T | null, panes: Partial<Record<T, () => void>>, covered: () => boolean = () => false) {
  // Every pane starts out of date: none has been painted yet.
  const stale = new Set<T>(Object.keys(panes) as T[]);
  const shown = (tab: T): void => {
    if (covered()) return;
    if (stale.delete(tab)) panes[tab]?.();
  };
  return {
    /** Paints `tab` now when it is on screen; otherwise when it is next shown. */
    paint(tab: T): void {
      const paint = panes[tab];
      if (!paint) return;
      if (current() !== tab || covered()) {
        stale.add(tab);
        return;
      }
      stale.delete(tab);
      paint();
    },
    /** `tab` has just come on screen: paints it if it missed an update. */
    shown,
    /** What covered the panes has gone: paints the one on screen if it missed an update. */
    uncovered(): void {
      const tab = current();
      if (tab) shown(tab);
    },
  };
}

/**
 * The panes' `covered`: while a session window is open over them, or the
 * page is hidden (the window minimised or closed to the menu bar, the
 * phone's app in the background).
 */
export function coveredBy(windowOpen: () => boolean): () => boolean {
  return () => windowOpen() || document.hidden;
}

/**
 * Paints the pane on screen once it can be seen again: its session window
 * closed, or the page shown. A web view that is shown again without a
 * `visibilitychange` (a window brought back from the menu bar) still gets
 * focus or a `pageshow`; each paints only what missed an update, so more
 * than one of them firing paints once.
 */
export function repaintWhenUncovered(panes: { uncovered(): void }, onWindowClosed: (cb: () => void) => void): void {
  onWindowClosed(() => panes.uncovered());
  const shown = () => {
    if (!document.hidden) panes.uncovered();
  };
  document.addEventListener("visibilitychange", shown);
  window.addEventListener("focus", shown);
  window.addEventListener("pageshow", shown);
}
