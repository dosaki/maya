/** How long a wait must last before its button shows a spinner. */
export const SHOW_AFTER_MS = 150;
/** How long a spinner, once shown, stays, so it does not flash. */
export const MIN_SHOWN_MS = 400;

export interface Pending {
  /** Runs `work` under `name`. Resolves undefined, without calling `work`, while `name` already runs. Rethrows. With `name` undefined it just runs `work`. */
  run<T>(name: string | undefined, work: () => Promise<T>): Promise<T | undefined>;
  running(name: string): boolean;
  /** Marks or unmarks every `[data-pending]` under `root` from the shown names. */
  apply(root: ParentNode | null | undefined): void;
}

/** The `data-pending` name of the control `el` is in, or undefined. */
export function pendingName(el: Element | null | undefined): string | undefined {
  return el?.closest("[data-pending]")?.getAttribute("data-pending") ?? undefined;
}

export function makePending(root: () => ParentNode = () => document): Pending {
  const running = new Set<string>();
  const shown = new Map<string, number>();
  const timers = new Set<ReturnType<typeof setTimeout>>();

  function apply(parent: ParentNode | null | undefined): void {
    if (!parent) return;
    for (const el of parent.querySelectorAll<HTMLElement>("[data-pending]")) {
      const name = el.getAttribute("data-pending") ?? "";
      const marked = el.classList.contains("is-pending");
      // Only a real button has `disabled`: on a span it would be a stray property no repaint clears.
      const button = el instanceof HTMLButtonElement ? el : null;
      if (shown.has(name)) {
        if (marked) {
          // Its owner re-enabled it meanwhile (a failed send): that is the truth to restore.
          if (button && !button.disabled) {
            el.setAttribute("data-pending-was-disabled", "0");
            button.disabled = true;
          }
          continue;
        }
        // A morph strips our marks and the stored value with them: the fresh
        // render's own `disabled` is the truth then.
        if (button && !el.hasAttribute("data-pending-was-disabled")) {
          el.setAttribute("data-pending-was-disabled", button.disabled ? "1" : "0");
        }
        if (button) button.disabled = true;
        el.setAttribute("aria-busy", "true");
        el.classList.add("is-pending");
      } else if (marked || el.hasAttribute("aria-busy")) {
        el.removeAttribute("aria-busy");
        el.classList.remove("is-pending");
        // Undo only what the spinner did: a button its owner disabled is the owner's to give back.
        if (button && el.getAttribute("data-pending-was-disabled") === "0") button.disabled = false;
        el.removeAttribute("data-pending-was-disabled");
      }
    }
  }

  async function run<T>(name: string | undefined, work: () => Promise<T>): Promise<T | undefined> {
    if (name === undefined) return work();
    if (running.has(name)) return undefined;
    running.add(name);
    const timer = setTimeout(() => {
      timers.delete(timer);
      shown.set(name, Date.now());
      apply(root());
    }, SHOW_AFTER_MS);
    timers.add(timer);
    const clear = () => {
      shown.delete(name);
      running.delete(name);
      apply(root());
    };
    try {
      return await work();
    } finally {
      clearTimeout(timer);
      timers.delete(timer);
      const since = shown.get(name);
      if (since === undefined) running.delete(name);
      else {
        // The caller gets its result now; the spinner and the guard stay for the hold.
        const hold = setTimeout(() => {
          timers.delete(hold);
          clear();
        }, Math.max(0, since + MIN_SHOWN_MS - Date.now()));
        timers.add(hold);
      }
    }
  }

  function reset(): void {
    for (const t of timers) clearTimeout(t);
    timers.clear();
    running.clear();
    shown.clear();
    apply(root());
  }

  const made: Pending = { run, running: (name) => running.has(name), apply };
  resets.set(made, reset);
  return made;
}

const resets = new WeakMap<Pending, () => void>();

/** Test-only: forgets every running and shown name of the shared `pending`. Unsafe while a command runs. */
export function resetPendingForTests(): void {
  resets.get(pending)?.();
}

export const pending: Pending = makePending();
