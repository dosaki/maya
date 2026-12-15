import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { makePending, pendingName } from "./pending";
import { morph } from "./morph";

function deferred<T = string>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const btn = () => document.querySelector("button")!;

describe("pending", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    document.body.innerHTML = `<button data-pending="x">Go</button>`;
  });
  afterEach(() => {
    vi.useRealTimers();
    document.body.innerHTML = "";
  });

  const make = () => makePending(() => document.body);

  it("does not mark before 150 ms", async () => {
    const p = make();
    void p.run("x", () => new Promise(() => {}));
    await vi.advanceTimersByTimeAsync(149);
    expect(btn().hasAttribute("aria-busy")).toBe(false);
  });

  it("marks after 150 ms", async () => {
    const p = make();
    void p.run("x", () => new Promise(() => {}));
    await vi.advanceTimersByTimeAsync(150);
    expect(btn().getAttribute("aria-busy")).toBe("true");
    expect(btn().classList.contains("is-pending")).toBe(true);
    expect(btn().disabled).toBe(true);
  });

  it("never marks a quick action", async () => {
    const p = make();
    const d = deferred();
    void p.run("x", () => d.promise);
    let everMarked = false;
    const mo = new MutationObserver(() => {
      if (btn().classList.contains("is-pending")) everMarked = true;
    });
    mo.observe(btn(), { attributes: true });
    await vi.advanceTimersByTimeAsync(100);
    d.resolve("ok");
    for (let t = 0; t < 90; t++) {
      await vi.advanceTimersByTimeAsync(10);
      if (btn().classList.contains("is-pending") || btn().hasAttribute("aria-busy")) everMarked = true;
    }
    expect(mo.takeRecords()).toHaveLength(0);
    expect(everMarked).toBe(false);
    expect(btn().disabled).toBe(false);
  });

  it("holds the mark for 400 ms once shown", async () => {
    const p = make();
    const d = deferred();
    void p.run("x", () => d.promise);
    await vi.advanceTimersByTimeAsync(200);
    d.resolve("ok");
    await vi.advanceTimersByTimeAsync(349);
    expect(btn().classList.contains("is-pending")).toBe(true);
    await vi.advanceTimersByTimeAsync(1);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(btn().hasAttribute("aria-busy")).toBe(false);
  });

  it("ends enabled when its owner re-enabled it during the run (a failed send)", async () => {
    const p = make();
    const d = deferred();
    btn().disabled = true;
    void p.run("x", () => d.promise).catch(() => undefined);
    await vi.advanceTimersByTimeAsync(150);
    expect(btn().disabled).toBe(true);
    btn().disabled = false;
    p.apply(document.body);
    expect(btn().disabled).toBe(true);
    d.reject(new Error("no"));
    await vi.advanceTimersByTimeAsync(500);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(btn().disabled).toBe(false);
  });

  it("ends disabled when its owner kept it disabled (Stop after a send)", async () => {
    const p = make();
    const d = deferred();
    btn().disabled = true;
    void p.run("x", () => d.promise);
    await vi.advanceTimersByTimeAsync(150);
    p.apply(document.body);
    d.resolve("ok");
    await vi.advanceTimersByTimeAsync(500);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(btn().disabled).toBe(true);
  });

  it("ignores a second run while one runs", async () => {
    const p = make();
    const d = deferred();
    const w2 = vi.fn(async () => "two");
    const w3 = vi.fn(async () => "three");
    const first = p.run("x", () => d.promise);
    expect(await p.run("x", w2)).toBeUndefined();
    expect(w2).not.toHaveBeenCalled();
    expect(p.running("x")).toBe(true);
    d.resolve("one");
    expect(await first).toBe("one");
    expect(await p.run("x", w3)).toBe("three");
    expect(w3).toHaveBeenCalled();
  });

  it("rethrows and clears on failure", async () => {
    const p = make();
    const d = deferred();
    const boom = new Error("boom");
    const result = p.run("x", () => d.promise).then(
      () => undefined,
      (e) => e,
    );
    await vi.advanceTimersByTimeAsync(300);
    d.reject(boom);
    await vi.advanceTimersByTimeAsync(250);
    expect(await result).toBe(boom);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(btn().disabled).toBe(false);
    expect(p.running("x")).toBe(false);
  });

  it("keeps a button disabled that was disabled before", async () => {
    btn().disabled = true;
    const p = make();
    const d = deferred();
    void p.run("x", () => d.promise);
    await vi.advanceTimersByTimeAsync(200);
    expect(btn().disabled).toBe(true);
    d.resolve("ok");
    await vi.advanceTimersByTimeAsync(400);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(btn().disabled).toBe(true);
  });

  it("marks a node that a morph put in place after the click", async () => {
    const p = make();
    const d = deferred();
    void p.run("x", () => d.promise);
    await vi.advanceTimersByTimeAsync(50);
    const fresh = document.createElement("button");
    fresh.setAttribute("data-pending", "x");
    fresh.textContent = "Go";
    morph(btn(), fresh);
    await vi.advanceTimersByTimeAsync(100);
    expect(btn().classList.contains("is-pending")).toBe(true);

    const again = document.createElement("button");
    again.setAttribute("data-pending", "x");
    again.textContent = "Go";
    morph(btn(), again);
    expect(btn().classList.contains("is-pending")).toBe(false);
    p.apply(document.body);
    expect(btn().classList.contains("is-pending")).toBe(true);
    expect(btn().disabled).toBe(true);
  });

  it("settles run when work settles, while the mark stays for the hold", async () => {
    const p = make();
    const d = deferred();
    let settled = false;
    void p.run("x", () => d.promise).then(() => (settled = true));
    await vi.advanceTimersByTimeAsync(200);
    d.resolve("ok");
    await vi.advanceTimersByTimeAsync(0);
    expect(settled).toBe(true);
    await vi.advanceTimersByTimeAsync(349);
    expect(btn().classList.contains("is-pending")).toBe(true);
    expect(p.running("x")).toBe(true);
    await vi.advanceTimersByTimeAsync(1);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(p.running("x")).toBe(false);
  });

  it("rejects run at once on failure, too", async () => {
    const p = make();
    const d = deferred();
    let rejected = false;
    p.run("x", () => d.promise).catch(() => (rejected = true));
    await vi.advanceTimersByTimeAsync(200);
    d.reject(new Error("boom"));
    await vi.advanceTimersByTimeAsync(0);
    expect(rejected).toBe(true);
    expect(btn().classList.contains("is-pending")).toBe(true);
  });

  it("keeps the stored disabled value when a repaint only dropped the class", async () => {
    const p = make();
    const d = deferred();
    void p.run("x", () => d.promise);
    await vi.advanceTimersByTimeAsync(200);
    btn().classList.remove("is-pending");
    p.apply(document.body);
    expect(btn().classList.contains("is-pending")).toBe(true);
    d.resolve("ok");
    await vi.advanceTimersByTimeAsync(400);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(btn().disabled).toBe(false);
  });

  it("marks a non-button without giving it a disabled property, and a morph while shown leaves it usable", async () => {
    document.body.innerHTML = `<div id="host"><span role="link" data-pending="x">link</span></div>`;
    const host = document.getElementById("host")!;
    const span = host.querySelector("span")!;
    const p = make();
    const d = deferred();
    void p.run("x", () => d.promise);
    await vi.advanceTimersByTimeAsync(150);
    expect(span.getAttribute("aria-busy")).toBe("true");
    expect(span.classList.contains("is-pending")).toBe(true);
    expect((span as unknown as { disabled?: boolean }).disabled).toBeUndefined();
    const fresh = document.createElement("div");
    fresh.innerHTML = `<span role="link" data-pending="x">link</span>`;
    morph(host, fresh);
    p.apply(host);
    expect(host.querySelector("span")).toBe(span);
    expect(span.classList.contains("is-pending")).toBe(true);
    d.resolve("ok");
    await vi.advanceTimersByTimeAsync(1000);
    expect(span.classList.contains("is-pending")).toBe(false);
    expect(span.hasAttribute("aria-busy")).toBe(false);
    expect((span as unknown as { disabled?: boolean }).disabled).not.toBe(true);
  });

  it("ends enabled when its owner disabled it at the click and gave it back on a failure after the spinner showed (a card option)", async () => {
    const p = make();
    const d = deferred();
    const result = p
      .run("x", async () => {
        btn().disabled = true;
        try {
          return await d.promise;
        } catch (e) {
          btn().disabled = false;
          throw e;
        }
      })
      .catch(() => "failed");
    await vi.advanceTimersByTimeAsync(150);
    expect(btn().classList.contains("is-pending")).toBe(true);
    await vi.advanceTimersByTimeAsync(150);
    d.reject(new Error("no terminal"));
    expect(await result).toBe("failed");
    expect(btn().disabled).toBe(false);
    await vi.advanceTimersByTimeAsync(1000);
    expect(btn().classList.contains("is-pending")).toBe(false);
    expect(btn().disabled).toBe(false);
  });

  it("runs work without a name", async () => {
    const p = make();
    const w = vi.fn(async () => 7);
    expect(await p.run(undefined, w)).toBe(7);
    await vi.advanceTimersByTimeAsync(1000);
    expect(w).toHaveBeenCalledTimes(1);
    expect(btn().classList.contains("is-pending")).toBe(false);
  });

  it("pendingName returns the closest [data-pending] ancestor's value", () => {
    document.body.innerHTML = `<div data-pending="outer"><button data-pending="inner"><span id="s">x</span></button></div><p id="q">y</p>`;
    expect(pendingName(document.getElementById("s"))).toBe("inner");
    expect(pendingName(document.getElementById("q"))).toBeUndefined();
    expect(pendingName(null)).toBeUndefined();
  });
});
