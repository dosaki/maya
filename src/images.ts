import { invoke } from "@tauri-apps/api/core";

/** Where a view's images come from: a session's own machine, or the main's chat. */
export type ImageSource = { kind: "session"; sessionId: string } | { kind: "chat" };

type Entry = { state: "loading"; done: Promise<void> } | { state: "ok"; url: string } | { state: "failed"; reason: string; at: number };

/** A failed image is asked again once this long has passed (a phone reconnecting, a busy assistant). */
export const FAILED_TTL_MS = 45_000;
/** How many loaded images are kept (each can be a few MB as a data URL); the least recently shown go first. */
export const KEPT_IMAGES = 40;

/** Each image asked for, keyed `${source key}|${link}`; a web image sits under `web|${link}` once its button is clicked. */
const cache = new Map<string, Entry>();

/** Empties the cache; for tests. */
export function resetImageCache(): void {
  cache.clear();
}

/** Marks a loaded image as the most recently shown, and drops the oldest ones beyond `KEPT_IMAGES`. */
function keep(key: string): void {
  const entry = cache.get(key);
  if (!entry) return;
  cache.delete(key);
  cache.set(key, entry);
  let loaded = 0;
  for (const [k, e] of cache) if (e.state === "ok" && !k.startsWith("web|")) loaded++;
  for (const [k, e] of cache) {
    if (loaded <= KEPT_IMAGES) break;
    if (e.state === "ok" && !k.startsWith("web|") && k !== key) {
      cache.delete(k);
      loaded--;
    }
  }
}

/**
 * Drops what is known of these links, so the next paint asks again: a reply
 * that names a file again may mean the file changed.
 */
export function forgetImages(source: ImageSource, links: string[]): void {
  for (const link of links) cache.delete(`${sourceKey(source)}|${link}`);
}

function sourceKey(source: ImageSource): string {
  return source.kind === "session" ? `session:${source.sessionId}` : "chat";
}

/** How a link is read: a web address, a link that is never loaded, or a file path for the backend. */
function classify(link: string): "web" | "refused" | "local" {
  if (/^https?:\/\//i.test(link)) return "web";
  if (/^file:/i.test(link)) return "local";
  // A Windows drive path (C:\x, C:/x) is a path; any other scheme is not.
  if (/^[a-z]:[\\/]/i.test(link)) return "local";
  if (/^[a-z][a-z0-9+.-]*:/i.test(link)) return "refused";
  return "local";
}

function fileName(link: string): string {
  const clean = link.replace(/[?#].*$/, "").replace(/[\\/]+$/, "");
  return clean.split(/[\\/]/).pop() || link;
}

function fallback(link: string, alt: string, reason: string): HTMLElement {
  const span = document.createElement("span");
  span.className = "md__img md__img--missing";
  span.textContent = `[${alt || fileName(link)}]`;
  span.title = `${link}: ${reason}`;
  return span;
}

function picture(url: string, alt: string): HTMLImageElement {
  const img = document.createElement("img");
  img.className = "md__img";
  img.src = url;
  img.alt = alt;
  img.addEventListener("click", () => {
    // An image inside a link follows the link, not the lightbox.
    if (img.closest("a[href]")) return;
    openImage(url, alt);
  });
  return img;
}

function host(link: string): string {
  try { return new URL(link).host; } catch { return link; }
}

/** The element for a link in this cache state; a loading local image keeps its placeholder. */
function build(link: string, alt: string, key: string, entry: Entry | undefined, placeholder: HTMLElement): HTMLElement {
  if (entry?.state === "ok") return picture(entry.url, alt);
  if (entry?.state === "failed") return fallback(link, alt, entry.reason);
  placeholder.setAttribute("data-key", key);
  return placeholder;
}

/** Swaps every placeholder of `key` now on the page for what the cache holds. */
function settle(key: string, link: string): void {
  for (const el of document.querySelectorAll<HTMLElement>(".md__img[data-key]")) {
    if (el.getAttribute("data-key") !== key) continue;
    el.replaceWith(build(link, el.getAttribute("data-alt") ?? "", key, cache.get(key), el));
  }
}

function load(source: ImageSource, link: string, key: string): Promise<void> {
  let finish!: () => void;
  const mine: Entry = { state: "loading", done: new Promise<void>((r) => { finish = r; }) };
  cache.set(key, mine);
  const asked = source.kind === "session" ? invoke<{ url: string }>("session_image", { sessionId: source.sessionId, path: link }) : invoke<{ url: string }>("chat_image", { path: link });
  // A result that arrives after the entry was forgotten or replaced is stale.
  const current = () => cache.get(key) === mine;
  asked.then(
    (r) => {
      if (!current()) return;
      cache.set(key, { state: "ok", url: r.url });
      keep(key);
    },
    (e) => {
      if (!current()) return;
      cache.set(key, { state: "failed", reason: typeof e === "string" ? e : e instanceof Error ? e.message : "It could not be read.", at: Date.now() });
    },
  ).then(() => {
    settle(key, link);
    finish();
  });
  return mine.done;
}

/**
 * A session's local picture as a URL, from the same cache as `fillImages`
 * (so neither asks twice). `null` for a link that is refused or on the web
 * (the caller handles web links on a click) and for a picture that failed.
 */
export async function sessionImageUrl(sessionId: string, link: string): Promise<string | null> {
  if (classify(link) !== "local") return null;
  const key = `${sourceKey({ kind: "session", sessionId })}|${link}`;
  let entry = cache.get(key);
  if (!entry || (entry.state === "failed" && Date.now() - entry.at >= FAILED_TTL_MS)) {
    await load({ kind: "session", sessionId }, link, key);
    entry = cache.get(key);
  } else if (entry.state === "loading") {
    await entry.done;
    entry = cache.get(key);
  }
  if (entry?.state !== "ok") return null;
  keep(key);
  return entry.url;
}

/**
 * Turns each image placeholder under `root` into what it should show: the
 * image once loaded (asked for once per source and link), a button for a web
 * image, or the fallback. Nothing from the web is fetched before a click.
 */
export function fillImages(root: HTMLElement, source: ImageSource | undefined): void {
  for (const el of root.querySelectorAll<HTMLElement>("span.md__img[data-src]")) {
    const link = el.getAttribute("data-src") ?? "";
    const alt = el.getAttribute("data-alt") ?? "";
    const kind = classify(link);
    if (kind === "refused") { el.replaceWith(fallback(link, alt, "Only image files and web images can be shown.")); continue; }
    if (!source) { el.replaceWith(fallback(link, alt, "Images are not shown here.")); continue; }
    if (kind === "web") {
      const key = `web|${link}`;
      if (cache.get(key)?.state === "ok") { el.replaceWith(picture(link, alt)); continue; }
      const button = document.createElement("button");
      button.type = "button";
      button.className = "md__img md__img--web";
      button.textContent = `Load image from ${host(link)}`;
      button.title = link;
      button.addEventListener("click", () => {
        cache.set(key, { state: "ok", url: link });
        button.replaceWith(picture(link, alt));
      });
      el.replaceWith(button);
      continue;
    }
    const key = `${sourceKey(source)}|${link}`;
    const known = cache.get(key);
    if (!known || (known.state === "failed" && Date.now() - known.at >= FAILED_TTL_MS)) load(source, link, key);
    else if (known.state === "ok") keep(key);
    el.replaceWith(build(link, alt, key, cache.get(key), el));
  }
}

/** Shows an image full size over the page; a click or Escape closes it. */
export function openImage(src: string, alt: string): void {
  const box = document.createElement("div");
  box.className = "md-lightbox";
  const img = document.createElement("img");
  img.src = src;
  img.alt = alt;
  box.append(img);
  const close = () => {
    window.removeEventListener("keydown", onKey, true);
    box.remove();
  };
  // Capture phase: the viewer behind closes on Escape, and must not see this one.
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.stopPropagation();
    e.preventDefault();
    close();
  };
  window.addEventListener("keydown", onKey, true);
  box.addEventListener("click", close);
  document.body.append(box);
}
