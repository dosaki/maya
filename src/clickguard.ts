/**
 * Keeps the board from repainting under the cursor. Repaints are deferred
 * while a pointer button is down or the pointer has moved over the board in
 * the last `settleMs`; as a last resort, a click landing within
 * `clickWindowMs` of a repaint that moved a different target under the
 * pointer is ignored. A repaint that left the same target in place never
 * blocks a click: the person stopped on it deliberately.
 */
export interface ClickGuard {
  /** Records a repaint; `movedUnderPointer` defaults to true (guard). */
  markPaint(nowMs: number, opts?: { movedUnderPointer: boolean }): void;
  allowClick(nowMs: number): boolean;
  setPointerDown(down: boolean): void;
  markPointerMove(nowMs: number): void;
  markPointerLeave(): void;
  canPaint(nowMs: number): boolean;
}

export function makeClickGuard(opts: { clickWindowMs: number; settleMs: number } = { clickWindowMs: 120, settleMs: 300 }): ClickGuard {
  let lastPaint = Number.NEGATIVE_INFINITY;
  let lastMove = Number.NEGATIVE_INFINITY;
  let pointerDown = false;
  return {
    markPaint: (nowMs, opts = { movedUnderPointer: true }) => {
      if (opts.movedUnderPointer) lastPaint = nowMs;
    },
    allowClick: (nowMs) => nowMs - lastPaint > opts.clickWindowMs,
    setPointerDown: (down) => {
      pointerDown = down;
    },
    markPointerMove: (nowMs) => {
      lastMove = nowMs;
    },
    markPointerLeave: () => {
      lastMove = Number.NEGATIVE_INFINITY;
    },
    canPaint: (nowMs) => !pointerDown && nowMs - lastMove > opts.settleMs,
  };
}

/**
 * What sits under the pointer, as a comparable key: the card (by session
 * id) or the My Work row (by its key), and the control in it. Two rows with
 * the same buttons give different keys, so one sliding into the other's
 * place counts as a move.
 */
export function targetKey(el: Element | null): string {
  const holder = el?.closest<HTMLElement>(".card, [data-row]");
  const id = holder?.dataset.sessionId ?? holder?.dataset.row ?? "";
  const action = el?.closest<HTMLElement>("[data-action]")?.dataset.action ?? "";
  return `${id}:${action}`;
}

/**
 * Repaints with `paint` and tells `guard` whether that put a different
 * target under the pointer at `at` (null: the pointer is elsewhere).
 */
export function paintUnder(
  guard: ClickGuard,
  at: { x: number; y: number } | null,
  paint: () => void,
  find: (x: number, y: number) => Element | null = (x, y) => document.elementFromPoint(x, y),
): void {
  const key = () => (at ? targetKey(find(at.x, at.y)) : "");
  const before = key();
  paint();
  guard.markPaint(Date.now(), { movedUnderPointer: key() !== before });
}
