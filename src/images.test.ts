import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

import { FAILED_TTL_MS, KEPT_IMAGES, forgetImages, openImage, resetImageCache, sessionImageUrl } from "./images";
import { renderMarkdown } from "./markdown";

const session = { kind: "session", sessionId: "s1" } as const;
const flush = () => new Promise((r) => setTimeout(r, 0));

describe("images in rendered Markdown", () => {
  beforeEach(() => {
    invoke.mockReset();
    resetImageCache();
    vi.useRealTimers();
    document.body.innerHTML = "";
  });

  it("a local image loads once and is cached", async () => {
    invoke.mockResolvedValue({ url: "data:image/png;base64,AAAA" });
    const a = renderMarkdown("![c](/once.png)", { images: session });
    const b = renderMarkdown("![c](/once.png)", { images: session });
    document.body.append(a, b);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("session_image", { sessionId: "s1", path: "/once.png" });
    await flush();
    for (const img of document.querySelectorAll("img.md__img")) expect(img.getAttribute("src")).toBe("data:image/png;base64,AAAA");
    expect(document.querySelectorAll("img.md__img").length).toBe(2);
    const c = renderMarkdown("![c](/once.png)", { images: session });
    expect(c.querySelector("img.md__img")?.getAttribute("src")).toBe("data:image/png;base64,AAAA");
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("chat images ask chat_image", () => {
    invoke.mockResolvedValue({ url: "data:image/png;base64,AAAA" });
    renderMarkdown("![c](/chat.png)", { images: { kind: "chat" } });
    expect(invoke).toHaveBeenCalledWith("chat_image", { path: "/chat.png" });
  });

  it("sends the link as the reply wrote it", () => {
    invoke.mockReturnValue(new Promise(() => {}));
    renderMarkdown("![c](<my chart.png>)", { images: session });
    expect(invoke).toHaveBeenCalledWith("session_image", { sessionId: "s1", path: "my chart.png" });
    renderMarkdown('![c](out/a.png "t")', { images: session });
    expect(invoke).toHaveBeenCalledWith("session_image", { sessionId: "s1", path: "out/a.png" });
  });

  it("a failed image shows the fallback and is not asked again", async () => {
    invoke.mockRejectedValue("The session never showed that image.");
    document.body.append(renderMarkdown("![c](/bad.png)", { images: session }));
    await flush();
    const miss = document.querySelector(".md__img--missing")!;
    expect(miss.textContent).toBe("[c]");
    expect(miss.getAttribute("title")).toBe("/bad.png: The session never showed that image.");
    const again = renderMarkdown("![c](/bad.png)", { images: session });
    expect(again.querySelector(".md__img--missing")).not.toBeNull();
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("a web image waits for a click", () => {
    const el = renderMarkdown("![w](https://ex.com/w.png)", { images: session });
    document.body.append(el);
    const button = el.querySelector("button")!;
    expect(button.textContent).toBe("Load image from ex.com");
    expect(invoke).not.toHaveBeenCalled();
    button.click();
    expect(el.querySelector("button")).toBeNull();
    expect(el.querySelector("img.md__img")?.getAttribute("src")).toBe("https://ex.com/w.png");
    const later = renderMarkdown("![w](https://ex.com/w.png)", { images: session });
    expect(later.querySelector("img.md__img")?.getAttribute("src")).toBe("https://ex.com/w.png");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("a web image in a view with no source is the fallback, before and after a click", () => {
    const none = () => renderMarkdown("![w](https://nosrc.com/w.png)");
    for (const el of [none()]) {
      expect(el.querySelector(".md__img--missing")).not.toBeNull();
      expect(el.querySelector("button")).toBeNull();
    }
    const el = renderMarkdown("![w](https://nosrc.com/w.png)", { images: session });
    el.querySelector("button")!.click();
    const after = none();
    expect(after.querySelector(".md__img--missing")).not.toBeNull();
    expect(after.querySelector("button, img")).toBeNull();
  });

  it("a javascript: or data: link is never loaded", () => {
    const el = renderMarkdown("![a](javascript:alert(1)) ![b](data:image/png;base64,AAAA)", { images: session });
    expect(el.querySelectorAll(".md__img--missing").length).toBe(2);
    expect(el.querySelector("img")).toBeNull();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("the same render twice gives equal DOM for a loaded image", async () => {
    invoke.mockResolvedValue({ url: "data:image/png;base64,BBBB" });
    renderMarkdown("![c](/eq.png)", { images: session });
    await flush();
    const a = renderMarkdown("![c](/eq.png)", { images: session });
    const b = renderMarkdown("![c](/eq.png)", { images: session });
    expect(a.isEqualNode(b)).toBe(true);
  });

  it("clicking an image opens it full size; Escape closes it and stays out of the viewer", async () => {
    invoke.mockResolvedValue({ url: "data:image/png;base64,CCCC" });
    document.body.append(renderMarkdown("![c](/big.png)", { images: session }));
    await flush();
    document.querySelector<HTMLImageElement>("img.md__img")!.click();
    const box = document.querySelector(".md-lightbox")!;
    expect(box.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,CCCC");
    const viewer = vi.fn();
    document.addEventListener("keydown", viewer);
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    document.removeEventListener("keydown", viewer);
    expect(document.querySelector(".md-lightbox")).toBeNull();
    expect(viewer).not.toHaveBeenCalled();
  });

  it("openImage closes on a click", () => {
    openImage("data:image/png;base64,DDDD", "d");
    document.querySelector<HTMLElement>(".md-lightbox")!.click();
    expect(document.querySelector(".md-lightbox")).toBeNull();
  });

  it("forgetting a link asks again on the next paint, once", async () => {
    invoke.mockResolvedValue({ url: "data:image/png;base64,OLD1" });
    document.body.append(renderMarkdown("![c](/chart.png)", { images: session }));
    await flush();
    expect(invoke).toHaveBeenCalledTimes(1);
    invoke.mockResolvedValue({ url: "data:image/png;base64,NEW1" });
    forgetImages(session, ["/chart.png"]);
    const again = renderMarkdown("![c](/chart.png)", { images: session });
    renderMarkdown("![c](/chart.png)", { images: session });
    expect(invoke).toHaveBeenCalledTimes(2);
    document.body.append(again);
    await flush();
    expect(again.querySelector("img.md__img")?.getAttribute("src")).toBe("data:image/png;base64,NEW1");
  });

  it("a failed image is asked again only after the time-to-live", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    invoke.mockRejectedValue("Not now.");
    renderMarkdown("![c](/late.png)", { images: session });
    await flush();
    expect(invoke).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(FAILED_TTL_MS - 1);
    renderMarkdown("![c](/late.png)", { images: session });
    expect(invoke).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1);
    invoke.mockResolvedValue({ url: "data:image/png;base64,EEEE" });
    const el = renderMarkdown("![c](/late.png)", { images: session });
    expect(invoke).toHaveBeenCalledTimes(2);
    document.body.append(el);
    await flush();
    expect(el.querySelector("img.md__img")).not.toBeNull();
  });

  it("keeps at most KEPT_IMAGES loaded images, and asks again for an evicted one", async () => {
    invoke.mockImplementation((_cmd: string, args: { path: string }) => Promise.resolve({ url: `data:image/png;base64,${args.path}` }));
    for (let i = 0; i <= KEPT_IMAGES; i++) {
      renderMarkdown(`![c](/i${i}.png)`, { images: session });
      await flush();
    }
    expect(invoke).toHaveBeenCalledTimes(KEPT_IMAGES + 1);
    // /i0.png was the least recently shown, so it went; the others stayed.
    renderMarkdown("![c](/i1.png)", { images: session });
    expect(invoke).toHaveBeenCalledTimes(KEPT_IMAGES + 1);
    renderMarkdown("![c](/i0.png)", { images: session });
    expect(invoke).toHaveBeenCalledTimes(KEPT_IMAGES + 2);
  });

  it("an image inside a link does not open the lightbox", async () => {
    invoke.mockResolvedValue({ url: "data:image/png;base64,FFFF" });
    document.body.append(renderMarkdown("[![c](/linked.png)](https://ex.com/p)", { images: session }));
    await flush();
    document.querySelector<HTMLImageElement>("a img.md__img")!.click();
    expect(document.querySelector(".md-lightbox")).toBeNull();
  });

  describe("sessionImageUrl", () => {
    it("resolves to the data URL from session_image, asking once", async () => {
      invoke.mockResolvedValue({ url: "data:image/png;base64,BBBB" });
      const [a, b] = await Promise.all([sessionImageUrl("s1", "/p.png"), sessionImageUrl("s1", "/p.png")]);
      expect(a).toBe("data:image/png;base64,BBBB");
      expect(b).toBe(a);
      expect(await sessionImageUrl("s1", "/p.png")).toBe(a);
      expect(invoke).toHaveBeenCalledTimes(1);
      expect(invoke).toHaveBeenCalledWith("session_image", { sessionId: "s1", path: "/p.png" });
    });

    it("is null for a refused or web link, without asking", async () => {
      expect(await sessionImageUrl("s1", "javascript:alert(1)")).toBeNull();
      expect(await sessionImageUrl("s1", "https://example.com/a.png")).toBeNull();
      expect(invoke).not.toHaveBeenCalled();
    });

    it("a failed fetch is null and is retried only after the time-to-live", async () => {
      vi.useFakeTimers();
      invoke.mockRejectedValueOnce("gone");
      expect(await sessionImageUrl("s1", "/f.png")).toBeNull();
      expect(await sessionImageUrl("s1", "/f.png")).toBeNull();
      expect(invoke).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(FAILED_TTL_MS);
      invoke.mockResolvedValueOnce({ url: "data:image/png;base64,CCCC" });
      expect(await sessionImageUrl("s1", "/f.png")).toBe("data:image/png;base64,CCCC");
      expect(invoke).toHaveBeenCalledTimes(2);
    });

    it("a picture fillImages loaded resolves without asking, and the other way round", async () => {
      invoke.mockResolvedValue({ url: "data:image/png;base64,DDDD" });
      renderMarkdown("![c](/x.png)", { images: session });
      await flush();
      expect(await sessionImageUrl("s1", "/x.png")).toBe("data:image/png;base64,DDDD");
      expect(invoke).toHaveBeenCalledTimes(1);
      const pending = sessionImageUrl("s1", "/y.png");
      const root = renderMarkdown("![c](/y.png)", { images: session });
      document.body.append(root);
      expect(await pending).toBe("data:image/png;base64,DDDD");
      await flush();
      expect(invoke).toHaveBeenCalledTimes(2);
      expect(root.querySelector("img.md__img")?.getAttribute("src")).toBe("data:image/png;base64,DDDD");
    });
  });
});
