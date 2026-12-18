import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import dockerfile from "highlight.js/lib/languages/dockerfile";
import go from "highlight.js/lib/languages/go";
import ini from "highlight.js/lib/languages/ini";
import java from "highlight.js/lib/languages/java";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import kotlin from "highlight.js/lib/languages/kotlin";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import shell from "highlight.js/lib/languages/shell";
import sql from "highlight.js/lib/languages/sql";
import swift from "highlight.js/lib/languages/swift";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";
import { marked } from "marked";
import { fillImages, type ImageSource } from "./images";

export type { ImageSource };

/** The languages agents write most; each also answers to its short names (sh, ts, py, yml, html, toml through ini). */
const LANGUAGES = { bash, css, diff, dockerfile, go, ini, java, javascript, json, kotlin, python, rust, shell, sql, swift, typescript, xml, yaml };
for (const [name, language] of Object.entries(LANGUAGES)) hljs.registerLanguage(name, language);

marked.setOptions({ gfm: true, breaks: true });
marked.use({
  renderer: {
    /** A placeholder Maya fills after sanitising (see images.ts); the link is the one the reply wrote. */
    image(token) {
      const esc = (v: string) => v.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
      return `<span class="md__img" data-src="${esc(linkTarget(token.raw, token.href))}" data-alt="${esc(token.text)}"></span>`;
    },
    /**
     * A fence that names a language Maya knows is coloured; any other is left
     * to marked, plain. No guessing: a guess colours logs and output oddly.
     */
    code({ text, lang }) {
      const name = (lang ?? "").trim().split(/\s+/)[0].toLowerCase();
      if (!name || !hljs.getLanguage(name)) return false;
      const html = hljs.highlight(text, { language: name, ignoreIllegals: true }).value;
      return `<pre><code class="hljs language-${name}">${html}\n</code></pre>\n`;
    },
  },
});

/**
 * The link of `![alt](target "title")` as written: no <>, no title, not
 * percent-encoded. The backend matches it byte for byte against the reply.
 */
export function linkTarget(raw: string, href: string): string {
  const at = raw.indexOf("](");
  if (at < 0) return href;
  const rest = raw.slice(at + 2).replace(/^\s+/, "");
  if (rest.startsWith("<")) {
    const end = rest.indexOf(">");
    return end < 0 ? href : rest.slice(1, end);
  }
  let depth = 0;
  for (let i = 0; i < rest.length; i++) {
    const c = rest[i];
    if (c === "\\") { i++; continue; }
    if (/\s/.test(c)) return rest.slice(0, i);
    if (c === "(") depth++;
    else if (c === ")") { if (depth === 0) return rest.slice(0, i); depth--; }
  }
  return rest || href;
}

/** The image links of a text, as `renderMarkdown` sends them to be loaded. */
export function imageLinks(text: string): string[] {
  const links: string[] = [];
  marked.walkTokens(marked.lexer(text), (t) => {
    if (t.type === "image") links.push(linkTarget(t.raw, (t as { href: string }).href));
  });
  return links;
}

/** How many rendered texts are kept: a window's history holds at most a few hundred turns. */
const KEPT = 400;
/** Each text rendered lately, as a node never put on the page, newest last. */
const rendered = new Map<string, HTMLElement>();

/**
 * Markdown to a sanitised element. Scripts, event handlers, remote media,
 * form widgets and javascript: links are dropped; what remains is inert text
 * and links. An image becomes a placeholder that `fillImages` settles: shown
 * only when `opts.images` says where it comes from, else the fallback.
 * A text seen lately is not parsed again: every repaint of a session's
 * window renders its whole history, and only the newest turn is new. Each
 * call gets its own copy.
 */
export function renderMarkdown(text: string, opts: { images?: ImageSource } = {}): HTMLElement {
  let kept = rendered.get(text);
  if (kept) rendered.delete(text);
  else kept = parse(text);
  rendered.set(text, kept);
  if (rendered.size > KEPT) rendered.delete(rendered.keys().next().value!);
  const copy = kept.cloneNode(true) as HTMLElement;
  // A copy has no listeners: its Copy buttons are wired afresh.
  for (const button of copy.querySelectorAll<HTMLButtonElement>("pre > button.md__copy")) wireCopy(button, button.parentElement!.querySelector("code")!);
  fillImages(copy, opts.images);
  return copy;
}

function parse(text: string): HTMLElement {
  const root = document.createElement("div");
  root.className = "md";
  const html = marked.parse(text, { async: false }) as string;
  root.innerHTML = DOMPurify.sanitize(html, {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ["img", "svg", "style", "form", "input", "button", "select", "textarea", "iframe", "object", "embed", "video", "audio", "source", "picture", "track"],
    FORBID_ATTR: ["style", "poster", "srcset"],
  });
  for (const a of root.querySelectorAll("a")) {
    a.setAttribute("rel", "noopener noreferrer");
    const href = a.getAttribute("href") ?? "";
    if (!/^https?:\/\//i.test(href)) a.removeAttribute("href");
  }
  // Added after sanitising, which drops every button the text might carry.
  // Only a fenced block has a <code> inside; a raw <pre> in the text has none.
  for (const code of root.querySelectorAll("pre > code")) code.parentElement!.append(copyButton());
  return root;
}

/** How long the button says "Copied" before it offers to copy again. */
const COPIED_MS = 1500;

/**
 * A Copy button for a code block, in its corner: once `wireCopy` wired it, a
 * click puts the block's text on the clipboard. Its label is its accessible
 * name, so a screen reader hears "Copied" too.
 */
function copyButton(): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "md__copy";
  button.title = "Copy code";
  button.textContent = "Copy";
  return button;
}

/** Makes `button` copy `code`'s text on a click. */
function wireCopy(button: HTMLButtonElement, code: Element): void {
  let restore = 0;
  button.addEventListener("click", () => {
    void navigator.clipboard?.writeText(code.textContent ?? "").then(() => {
      button.textContent = "Copied";
      window.clearTimeout(restore);
      restore = window.setTimeout(() => { button.textContent = "Copy"; }, COPIED_MS);
    });
  });
}
