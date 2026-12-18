# Markdown and images in every view: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Native session's terminal look shows the latest reply as Markdown above the live terminal, and every Markdown view shows the images an agent writes.

**Architecture:**
- **Reading images (Rust, `core/src/image.rs`):** Maya resolves an image link to a file, checks the file's kind from its first bytes, and returns it as a data URL.
- **Images from another machine:** a new `CommandKind::Image` reaches a session's own machine, and a new `Request::ChatImage` reaches the main's chat. Both are gated by `CAP_IMAGES`. A machine serves an image to the network only when the path appears in that session's or chat's replies.
- **Web side:** `renderMarkdown` gains an image source. Image links become placeholders that `src/images.ts` fills from a cache. A web image waits behind a button.

**Tech Stack:**
- Rust: maya-core, Tauri 2 desktop and mobile, `base64`.
- TypeScript: `marked`, DOMPurify, vitest/jsdom.

**Spec:** docs/superpowers/specs/2026-12-18-markdown-images-design.md

## Global Constraints

- **Image kinds:** PNG, JPEG, GIF and WebP only, judged by their first bytes, never by the file name. SVG is never shown.
- **Size limit:** at most 10 MB, so `MAX_IMAGE_BYTES = 10 * 1024 * 1024`.
- **Which paths:** an absolute path, a `~/` path or a `file://` URL. A relative path is resolved against the session's folder and must stay inside it once canonicalised.
- **Network gate:** a machine serves an image to the network only when the exact link text appears in one of the session's assistant or peer turns that `session_history` returns. For the chat, it must appear in one of Maya's turns.
- **Capability:** `CAP_IMAGES = "images"`. Nothing sends an `Image` or `ChatImage` to a Maya that didn't announce it. A Maya that can't fetch an image shows the fallback.
- **Web images (`http://` or `https://`):** shown as a button, `Load image from <host>`. Nothing is fetched before the click.
- **No images, fallback instead:** user turns, tool output, diffs and release notes.
- **Fallback:** a `<span class="md__img md__img--missing">` with the text `[<alt or file name>]` and a title of `<link>: <reason>`.
- **Sanitiser:** DOMPurify keeps forbidding `img`. Image elements are built by Maya in `src/images.ts` after sanitising.
- **Repaints:** use `morph`, never `replaceChildren`. An image that has loaded is not fetched again on a repaint.
- **Reply panel fold:** remembered in `localStorage` under `maya.replyPanel` (`"folded"` or `"open"`). The default is open.
- **Wording:** say "this machine", not "this Mac". Don't run `cargo fmt`.
- **Release:** version 0.78.0 (a `feat`), with a `RELEASE_NOTES.md` section.

## Review Focus

1. **A repaint while the reply panel changes must not remount or blank the live terminal.** The panel is patched with `morph` next to `.modal__live`, so the xterm element and its handle survive. Test in Task 5.
2. **A link with `..` or a symlink that leaves the session's folder is refused.** Test in Task 1.
3. **A file named `.png` that is really text (for example a private key) is refused,** whichever way it is reached. Test in Task 1.
4. **A phone or another Maya asking for a path that the session never wrote is refused,** even when the file is a real image. Test in Task 3.
5. **The same image in many turns is fetched once.** A failed fetch is not retried in a loop on each repaint. Test in Task 4.

---

### Task 1: Reading an image file (core)

**Files:**
- Create: `core/src/image.rs` (register `pub mod image;` in `core/src/lib.rs`)

**Interfaces:**
- Produces:
  - `pub const MAX_IMAGE_BYTES: u64`
  - `#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)] #[serde(rename_all = "camelCase")] pub struct ImageData { pub url: String }`. `url` is `data:<mime>;base64,<…>`.
  - `pub fn resolve(link: &str, folder: Option<&Path>) -> Result<PathBuf, String>`
  - `pub fn read(link: &str, folder: Option<&Path>) -> Result<ImageData, String>`
  - `pub fn mentioned<'a>(texts: impl IntoIterator<Item = &'a str>, link: &str) -> bool`. True when `link` is not empty and some text contains it.
  - Error texts, which are exact copy:
    - `NOT_AN_IMAGE = "That file is not a PNG, JPEG, GIF or WebP image."`
    - `TOO_BIG = "That image is larger than 10 MB."`
    - `OUTSIDE = "That path is outside the session's folder."`
    - `NO_FOLDER = "A relative image path needs the session's folder."`
    - `NOT_MENTIONED = "The session never showed that image."`

- [ ] **Step 1: Write the failing tests** (in `image.rs`, `#[cfg(test)]`, using a `tempfile` directory)
  - `reads_a_png_as_a_data_url`: a file holding the PNG signature `89 50 4E 47 0D 0A 1A 0A` and a few more bytes. `read(abs, None)` gives a `url` starting with `data:image/png;base64,`.
  - `sniffs_jpeg_gif_webp`: the prefixes `FF D8 FF`, `GIF87a` and `GIF89a`, and `RIFF????WEBP`, map to `image/jpeg`, `image/gif` and `image/webp`.
  - `a_png_name_on_text_is_refused`: `key.png` containing `-----BEGIN OPENSSH PRIVATE KEY-----` gives `Err(NOT_AN_IMAGE)`.
  - `an_svg_is_refused`: `<svg xmlns=…>` in `a.svg` gives `Err(NOT_AN_IMAGE)`.
  - `too_big_is_refused_before_reading`: a sparse file of `MAX_IMAGE_BYTES + 1` bytes (via `set_len`) with a PNG header gives `Err(TOO_BIG)`.
  - `relative_resolves_in_the_folder`: `resolve("out/chart.png", Some(dir))` returns `dir/out/chart.png`, canonicalised.
  - `relative_escape_is_refused`: `resolve("../x.png", Some(dir/sub))` gives `Err(OUTSIDE)`. On unix, a symlink inside the folder that points outside also gives `Err(OUTSIDE)`. Gate that case with `#[cfg(unix)]`.
  - `relative_without_folder_is_refused`: gives `Err(NO_FOLDER)`.
  - `file_url_and_home_resolve`: `file:///tmp/a.png` resolves to `/tmp/a.png`. `~/a.png` resolves to `config::expand_home`.
  - `angle_brackets_and_percent_escapes`: `<my chart.png>` and `my%20chart.png` both resolve to `my chart.png` in the folder.
  - `mentioned_needs_the_exact_link`: true for `["see ![c](/tmp/c.png)"]` with `/tmp/c.png`. False for `/tmp/d.png`, and false for an empty link.

- [ ] **Step 2: Run them to see them fail**
  - Run: `cargo test -p maya-core image::`
  - Expected: FAIL, because the module doesn't exist yet.

- [ ] **Step 3: Implement `resolve`, `read` and `mentioned`**
  - `resolve`:
    1. Trim the link and strip `<…>`.
    2. Strip a `file://` prefix and percent-decode.
    3. Expand `~/`.
    4. Use an absolute path as it is.
    5. Join a relative path to `folder`, canonicalise both, and require the result to start with the canonical folder.
  - `read`:
    1. Take the size from `metadata` first, then read the bytes.
    2. Sniff the first 12 bytes and base64 the bytes.
    3. A missing file gives `"No image at <path>."`.

- [ ] **Step 4: Run the tests to see them pass**
  - Run: `cargo test -p maya-core image::`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `feat: read image files named in Markdown, checked by their bytes`

### Task 2: The protocol and routing for images (core net)

**Files:**
- Modify:
  - `core/src/net/protocol.rs`
  - `core/src/net/merge.rs`
  - `core/src/net/routing.rs`
  - `core/src/net/server.rs`

**Interfaces:**
- Consumes: `image::ImageData` (Task 1).
- Produces:
  - `pub const CAP_IMAGES: &str = "images"`
  - `CommandKind::Image { session: String, path: String }`, where `target_of` gives `Target::Session(session)`.
  - `Request::ChatImage { path: String }`. The main answers it from its own chat.
  - `RemoteBoard.images: bool`, set in `server.rs` from `can(CAP_IMAGES)` next to `custom_resume`.
  - `pub fn merge::images_of(remotes: &[RemoteBoard], machine: &str) -> bool`
  - `pub const routing::NO_IMAGES: &str = "That machine's Maya is too old to show images."`
  - `pub fn routing::check_remote_images(boards: &[RemoteBoard], machine: &str) -> Result<(), String>`. It returns `Err(NO_IMAGES)` for a connected board without `images`, and `Ok` otherwise, as `check_remote_commands` does.

- [ ] **Step 1: Write the failing tests**
  - In `protocol.rs`: `CAP_IMAGES == "images"`. `CommandKind::Image` and `Request::ChatImage` round-trip through `encode` and `decode_up`.
  - In `routing.rs`: `target_of(&CommandKind::Image{session:"s3",..}) == Target::Session("s3")`. Add `check_remote_images` cases for old, away and new boards, mirroring `check_remote_commands_refuses_only_a_connected_older_maya`.
  - In `merge.rs`: `images_of_reads_the_machines_board`, like `custom_resume_of_reads_the_machines_board`.
  - In `server.rs`: `a_boards_images_counts_only_with_the_cap`, like `a_boards_custom_resume_counts_only_with_the_cap`.
  - Also in `server.rs`, `a_phone_image_request_to_an_older_assistant_is_refused`. A phone sends `Request::Command(CommandKind::Image{session of the assistant's card,..})`. The assistant paired without `CAP_IMAGES`, so the phone gets an error reply containing `NO_IMAGES`, and the assistant receives nothing.

- [ ] **Step 2: Run them to see them fail**
  - Run: `cargo test -p maya-core net::`
  - Expected: compile errors and FAIL.

- [ ] **Step 3: Implement**
  - Add the variants, the constant, the board field (`#[serde(default)]` where `RemoteBoard` is serialised), `images_of` and `check_remote_images`.
  - Add `CommandKind::Image { .. } => "image"` to the command-name match.
  - In the server's generic `Up::Request` forwarding arm, refuse a `CommandKind::Image` whose target board lacks `images`, using `NO_IMAGES`. Put this next to where the arm already refuses a `Routine` command.
  - Fix every `RemoteBoard { … }` literal in the tests (`images: false`).

- [ ] **Step 4: Run the tests to see them pass**
  - Run: `cargo test -p maya-core`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `feat: images travel between Mayas that can show them`

### Task 3: Serving images on desktop and phone (src-tauri, mobile)

**Files:**
- Modify:
  - `core/src/actions.rs`
  - `src-tauri/src/net_app.rs`
  - `src-tauri/src/lib.rs`
  - `src-tauri/src/listener.rs` (chat mention helper)
  - `mobile/src/commands.rs`, `mobile/src/hub.rs`, `mobile/src/lib.rs`

**Interfaces:**
- Consumes: Task 1 and Task 2.
- Produces, as Tauri commands with the same names and shapes on desktop and phone (the web side calls them):
  - `session_image(sessionId: string, path: string) -> ImageData`
  - `chat_image(path: string) -> ImageData`
  - Core:
    - `pub fn actions::session_image(l: &Local, session_id: &str, link: &str) -> Result<ImageData, String>` reads with the session's card `cwd` as the folder, with no mention check.
    - `pub fn actions::remote_image(l: &Local, session_id: &str, link: &str) -> Result<ImageData, String>` first requires `image::mentioned` over the `text` of the `assistant` and `peer` turns from `session_history`, else `Err(NOT_MENTIONED)`. Then it calls `session_image`.

- [ ] **Step 1: Write the failing tests**
  - In `core/src/actions.rs` tests, using the existing `Local` test helpers that other `session_history` tests use:
    - `remote_image_needs_the_link_in_a_reply`: a transcript whose assistant turn says `![c](chart.png)`, with a real PNG `chart.png` in the session's cwd. `remote_image(.., "chart.png")` is `Ok`.
    - `remote_image(.., "other.png")`, with `other.png` a real PNG in the same folder, is `Err(NOT_MENTIONED)`.
    - `a_link_the_user_typed_is_not_enough`: the link appears only in a user turn, so the result is `Err(NOT_MENTIONED)`.
  - In `src-tauri/src/net_app.rs` tests:
    - `caps_list` contains `CAP_IMAGES`.
    - A `chat_image_for_peer` helper, `fn chat_image_for_peer(turns: &[ChatTurn], link: &str) -> Result<ImageData, String>`, refuses a link that only a `"user"` turn holds and reads one that a `"maya"` turn holds.
  - In `mobile/src/hub.rs` tests: `phone_caps()` now ends with `CAP_IMAGES`, so update the existing assertion. The main's welcome caps set a `main_images` flag, and `chat_image` with the flag false gives `Err(NO_IMAGES)` without sending.

- [ ] **Step 2: Run them to see them fail**
  - Run: `cargo test -p maya-core actions:: && cargo test -p maya net_app && cargo test -p maya-mobile hub`. Use the crate names from `Cargo.toml` if they differ.
  - Expected: FAIL.

- [ ] **Step 3: Implement**
  - `net_app` executor arms:
    - `CommandKind::Image { session, path } => to_data(actions::remote_image(&l, &session, &path)?)`
    - `Request::ChatImage { path } => to_data(chat_image_for_peer(&listener::chat_history(app.state()), &path)?)`
  - Add `CAP_IMAGES` to `caps_list()`, and to the main's welcome caps in `lib.rs`'s `main_caps`.
  - Desktop `session_image`: for a remote card, first `check_remote_images`, then `route_data(.., CommandKind::Image{..})`. For a local card, `actions::session_image`.
  - Desktop `chat_image`: `image::read(path, None)`. The desktop chat is this machine's brain's.
  - Phone `session_image`: `hub.send(&session_id, |session| CommandKind::Image{session, path})`.
  - Phone `chat_image`: `hub.request(None, Request::ChatImage{path})` only when the main announced `CAP_IMAGES`.
  - Register both commands in each `invoke_handler`.

- [ ] **Step 4: Run the tests to see them pass**
  - Run: `cargo test --workspace`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `feat: session and chat images on every Maya and the phone`

### Task 4: Images in rendered Markdown (web)

**Files:**
- Create: `src/images.ts`, `src/images.test.ts`
- Modify: `src/markdown.ts`, `src/markdown.test.ts`, `src/styles.css`

**Interfaces:**
- Consumes: the commands `session_image` and `chat_image` (Task 3), which return `{ url: string }`.
- Produces:
  - `export type ImageSource = { kind: "session"; sessionId: string } | { kind: "chat" }`
  - `export function renderMarkdown(text: string, opts?: { images?: ImageSource }): HTMLElement`. The signature is the same for old callers.
  - `export function fillImages(root: HTMLElement, source: ImageSource | undefined): void` in `images.ts`, which `renderMarkdown` calls on each copy.
  - `export function openImage(src: string, alt: string): void`, the full-size overlay `.md-lightbox`.

- [ ] **Step 1: Write the failing tests** (vitest, mocking `@tauri-apps/api/core` `invoke`)
  - `markdown.test.ts`:
    - `images become placeholders, never raw img`: `renderMarkdown("![c](/a.png)")` has no `img` before filling, and has a `.md__img` with `data-src="/a.png"` and `data-alt="c"`. Raw `<img src=x onerror=…>` in the text still leaves no `img` and no handler.
    - `no source, no image`: `renderMarkdown("![c](/a.png)")` without `images` shows `.md__img--missing` with the text `[c]`.
  - `images.test.ts`:
    - `a local image loads once and is cached`: two renders of the same text with `{kind:"session",sessionId:"s1"}` call `invoke("session_image", {sessionId:"s1", path:"/a.png"})` exactly once. After it resolves, the document's placeholders become `img.md__img` with `src` = the returned url, and a third render gives the `img` at once.
    - `chat images ask chat_image`: with `{kind:"chat"}`, invoke is called with `"chat_image"`.
    - `a failed image shows the fallback and is not asked again`: invoke rejects with `"The session never showed that image."`. The placeholder becomes `.md__img--missing` with title `"/a.png: The session never showed that image."`, and a second render doesn't call invoke.
    - `a web image waits for a click`: `![w](https://ex.com/w.png)` renders a `button` with the text `Load image from ex.com`, and invoke is never called. A click replaces it with `img` src `https://ex.com/w.png`. A later render of the same text shows the `img` at once.
    - `a javascript: or data: link is never loaded`: both give the fallback.
    - `clicking an image opens it full size`: a `.md-lightbox` holding an `img` with the same src. `Escape` closes it, and the Escape doesn't reach the viewer's listener (`stopPropagation` in the capture phase).

- [ ] **Step 2: Run them to see them fail**
  - Run: `npx vitest run src/images.test.ts src/markdown.test.ts`
  - Expected: FAIL.

- [ ] **Step 3: Implement**
  - In `markdown.ts`, add a `marked` renderer `image({ href, text })` that returns `<span class="md__img" data-src="…" data-alt="…"></span>`, with both values HTML-escaped. Keep `img` in `FORBID_TAGS`.
  - The parsed-text cache stays keyed by text. `fillImages` runs on each clone.
  - The image cache in `images.ts` is a `Map<string, {state:"loading"} | {state:"ok", url} | {state:"failed", reason}>`, keyed `${source key}|${link}`.
  - When a load finishes, swap every `.md__img[data-key="<key>"]` currently in `document`.
  - CSS: `img.md__img { max-width: 100%; height: auto; cursor: zoom-in; }`. The lightbox is fixed and full-viewport, with the image fitted using `object-fit: contain`.

- [ ] **Step 4: Run the tests to see them pass**
  - Run: `npx vitest run && npx tsc --noEmit`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `feat: Markdown views show images, web ones on a click`

### Task 5: Images in the viewer and chat, and the reply panel over the Native terminal

**Files:**
- Modify:
  - `src/modal.ts`, `src/modal.test.ts`
  - `src/chat.ts`, `src/chat.test.ts`
  - `src/styles.css`

**Interfaces:**
- Consumes: `renderMarkdown(text, { images })` and `ImageSource` (Task 4).
- Produces:
  - `ModalHandlers.onToggleReply?(): void`
  - `ModalModel.replyFolded?: boolean`
  - `export function lastReply(turns: Turn[]): Turn | undefined`, the last `assistant` turn that isn't a notice.

- [ ] **Step 1: Write the failing tests**
  - `modal.test.ts`:
    - `assistant and peer turns get session images; user turns get none`: render with turns `user "![u](/u.png)"` and `assistant "![a](/a.png)"`. Only `/a.png` triggers `invoke("session_image", …)`, and the user turn shows `.md__img--missing`.
    - `the live look shows the latest reply above the terminal`: a Native card with `theme: "terminal"` and turns `[assistant "first", user "x", assistant "**second**"]`. The panel has `.modal__reply` before `.modal__live`, and `.modal__reply strong` has the text `second`.
    - `no reply yet`: no assistant turn shows `No reply yet.`
    - `folding hides the body and is remembered`: `replyFolded: true` renders the header and fold button (`aria-expanded="false"`) with no body. Clicking the button calls `onToggleReply`. The toggle writes `"folded"` or `"open"` to `localStorage["maya.replyPanel"]`.
    - `a new reply patches the panel and keeps the terminal`: open the viewer live (with `./live` mocked), load turns, then load a new reply. The same `.modal__live` element is still in the document, `mountLive` was called once, and `.modal__reply` shows the new text.
    - `turns still load while live`: `session_history` is invoked for a live Native session.
  - `chat.test.ts`: `Maya's turns get chat images; the user's do not`. Only Maya's `![m](/m.png)` calls `invoke("chat_image", {path:"/m.png"})`.

- [ ] **Step 2: Run them to see them fail**
  - Run: `npx vitest run src/modal.test.ts src/chat.test.ts`
  - Expected: FAIL.

- [ ] **Step 3: Implement**
  - In `modal.ts` history, pass `{ images: { kind: "session", sessionId: m.card.sessionId } }` for `assistant` and `peer` turns, and nothing for `user` turns.
  - In the live branch of `renderModal`, add the `.modal__reply` section before `.modal__live`:
    - a header with "Latest reply" and a fold button;
    - when open, a body with `lastReply`'s Markdown.
  - Remove the live early-returns from `loadTurns` and from the history fallback poll, so turns load while live.
  - In `patchModal`, `morph` `.modal__reply` in place, inserting it before `.modal__live` when it is new.
  - In `chat.ts`, pass `{ images: { kind: "chat" } }` for Maya's turns.
  - CSS: `.modal__reply` takes at most 40% of the panel's height and scrolls inside.

- [ ] **Step 4: Run the tests to see them pass**
  - Run: `npx vitest run && npx tsc --noEmit`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `feat: the latest reply over a Native session's terminal, and images in the viewer and chat`

### Task 6: Release 0.78.0

**Files:**
- Modify: the version files (via `sh scripts/set-version.sh 0.78.0`), `RELEASE_NOTES.md`, and the spec (a "Built in 0.78.0" line).

- [ ] **Step 1: Bump the version and check that `Cargo.lock` changed**
  - Run: `sh scripts/set-version.sh 0.78.0 && git diff --stat`
  - Expected: `Cargo.lock` is among the changed files.

- [ ] **Step 2: Add `# 0.78.0` with `## New` bullets to `RELEASE_NOTES.md`**
  - The reply panel over a Native session's terminal, which folds away.
  - Images that agents and Maya write now show in the viewer, the chat and on the phone.
  - Web images load only when you click them.

- [ ] **Step 3: Run the full suite**
  - Run: `cargo test --workspace && npx vitest run && npx tsc --noEmit`
  - Expected: all pass.

- [ ] **Step 4: Commit**
  - `chore(release): 0.78.0`, covering the version files and `RELEASE_NOTES.md`.
  - The spec line goes in its own `docs:` commit.
