import { describe, expect, it } from "vitest";
import raw from "./styles.css?raw";

// Windows checks the file out with CRLF line endings.
const styles = raw.replace(/\r\n/g, "\n");

/** The text inside the `@media (...)` block whose query is exactly `query`. */
function media(query: string): string {
  const start = styles.indexOf(`@media ${query} {`);
  if (start < 0) throw new Error(`styles.css has no "@media ${query}" block`);
  let depth = 0;
  for (let i = styles.indexOf("{", start); i < styles.length; i++) {
    if (styles[i] === "{") depth++;
    else if (styles[i] === "}" && --depth === 0) return styles.slice(styles.indexOf("{", start) + 1, i);
  }
  throw new Error("unclosed @media block");
}

describe("My Work's session columns", () => {
  // renderMyWork draws all four columns and marks the chosen tab's pair on
  // `.mywork__pair`; only the stylesheet hides the other pair.
  it("hides the pair the tabs did not pick", () => {
    expect(styles).toContain(
      ".mywork__pair[data-pair=active] :is(.column--idle, .column--completed),\n.mywork__pair[data-pair=rest] :is(.column--working, .column--awaiting) { display: none; }",
    );
  });

  it("shows all four, without the tabs, on a wide window", () => {
    const wide = media("(min-width: 1400px)");
    expect(wide).toMatch(/\.mywork__tabs \{ display: none; \}/);
    expect(wide).toMatch(/\.mywork__cols \{ grid-template-columns: repeat\(4, minmax\(0, 1fr\)\); \}/);
    // As specific as the hiding rule and after it, so it wins.
    expect(wide).toMatch(/\.mywork__pair\[data-pair\] \.column \{ display: flex; \}/);
    // To do keeps one column's width beside the four.
    expect(wide).toMatch(/\.mywork:not\(\.mywork--phone\) \{ grid-template-columns: minmax\(0, 1fr\) minmax\(0, 4fr\); \}/);
  });
});
