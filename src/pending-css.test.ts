import { describe, expect, it } from "vitest";
import styles from "./styles.css?raw";

// Windows checks the stylesheet out with CRLF line ends.
const css = "\n" + styles.replace(/\r\n/g, "\n");

/** The text between the braces of the first rule, at line start, whose selector is exactly `selector`. */
function block(selector: string, from = 0): string {
  const start = css.indexOf(`\n${selector} {`, from);
  if (start < 0) throw new Error(`styles.css has no "${selector}" rule`);
  const open = css.indexOf("{", start);
  return css.slice(open + 1, css.indexOf("}", open));
}

describe("a button waiting on Maya", () => {
  it("shows a progress cursor", () => {
    expect(block(".is-pending, .is-pending:disabled")).toContain("cursor: progress !important");
  });

  it("keeps full opacity against the :disabled rules, and a ring over a Send button's glyph", () => {
    expect(block(".is-pending, .is-pending:disabled")).toContain("opacity: 1 !important");
    expect(block(".is-pending::after")).toContain('content: "" !important');
  });

  it("hides its children and spins a ring", () => {
    expect(block(".is-pending > *")).toContain("visibility: hidden");
    expect(block(".is-pending::after")).toContain("maya-spin");
  });

  it("keeps a menu row's text and puts the ring at its right end", () => {
    expect(block(".menu__row.is-pending")).toContain("color: inherit !important");
    expect(block(".menu__row.is-pending > *")).toContain("visibility: visible !important");
    expect(block(".menu__row.is-pending::after")).toContain("inset: 0 .75em 0 auto");
  });

  it("draws the terminal Send's ring on ::before and keeps its glyph in the flow", () => {
    const sel = ".modal--terminal .modal__composer [data-action=send].is-pending";
    expect(block(`${sel}::after`)).toContain('content: "⏎" !important');
    expect(block(`${sel}::after`)).toContain("position: static");
    expect(block(`${sel}::before`)).toContain("maya-spin");
    const media = css.indexOf("@media (prefers-reduced-motion: reduce) {\n  .is-pending");
    const inner = css.slice(media, css.indexOf("\n}", media));
    expect(inner).toMatch(/\[data-action=send\]\.is-pending::before \{[^}]*animation: none/);
  });

  it("draws the ring in the gold buttons' text colour", () => {
    const rule = css.match(/\n([^\n{]*)\{ --pending-ring: var\(--on-gold\); \}/);
    expect(rule).not.toBeNull();
    const selectors = rule![1].split(",").map((s) => s.trim());
    for (const gold of [".card__btn--primary", ".settings__btn--gold", ".todo__btn--primary", ".update-bar__action--primary"]) expect(selectors).toContain(gold);
  });

  it("stops the ring under reduced motion", () => {
    const media = css.indexOf("@media (prefers-reduced-motion: reduce) {\n  .is-pending");
    expect(media).toBeGreaterThan(-1);
    const inner = css.slice(media, css.indexOf("\n}", media));
    expect(inner).toMatch(/\.is-pending:disabled \{ opacity: \.7 !important/);
    expect(inner).toMatch(/\.is-pending::after \{[^}]*animation: none/);
  });
});
