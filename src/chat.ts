import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { composerKey } from "./keys";
import { forgetImages } from "./images";
import { imageLinks, renderMarkdown } from "./markdown";
import { keepEqualChildren } from "./morph";
import { showToast } from "./toast";

/** Forgets the images of each of Maya's turns in `next` that `prev` did not hold, so a reply naming a file again shows it afresh. */
export function forgetNewChatImages(prev: ChatTurn[], next: ChatTurn[]): void {
  for (const t of next) {
    if (t.who === "user") continue;
    if (prev.some((p) => p.at === t.at && p.who === t.who && p.text === t.text)) continue;
    forgetImages({ kind: "chat" }, imageLinks(t.text));
  }
}

export type Dot = "idle" | "working" | "waiting" | "unread";

export interface ChatTurn {
  who: "user" | "maya" | string;
  text: string;
  at: number;
  via: "voice" | "chat" | "phone" | "maya";
}

export interface BrainStatus {
  dot: Dot;
  /** The batch waiting in the action window; `until` is null until her announcement has been said. */
  pending: { say: string; until: number | null } | null;
  job: string | null;
  ready: boolean;
  /** On an assistant, where her brain is dormant: the note Chat shows instead of the input. */
  dormant?: string | null;
}

export interface ChatModel {
  turns: ChatTurn[];
  status: BrainStatus;
  draft: string;
  /** A Send button beside the input, for a screen with no Enter key to hand. */
  sendButton?: boolean;
}

export interface ChatHandlers {
  onSend(text: string): void;
  onCancel(): void;
  onStop(): void;
  /** Open an http(s) link from one of her turns in the browser. */
  onOpenLink(url: string): void;
}

const IDLE: BrainStatus = { dot: "idle", pending: null, job: null, ready: false, dormant: null };

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** Whole seconds left on a pending batch, never below zero; null while its clock has not started. */
export function secondsLeft(until: number | null, now = Date.now()): number | null {
  return until === null ? null : Math.max(0, Math.ceil((until - now) / 1000));
}

/** Sets the pending box's seconds label in `root` and touches nothing else. */
export function tickCountdown(root: HTMLElement, until: number | null, now = Date.now()): void {
  const label = root.querySelector<HTMLElement>(".chat__pending-left");
  if (!label) return;
  const left = secondsLeft(until, now);
  label.textContent = left === null ? "" : `${left}s`;
}

/**
 * The conversation, the pending box, the input and Stop. Her text is
 * sanitised markdown (see `renderMarkdown`); the user's is set as text.
 * While her brain is dormant (an assistant) only the conversation and the dormant note show.
 */
export function renderChat(m: ChatModel, h: ChatHandlers): HTMLElement {
  const root = el("div", "chat");
  const log = el("div", "chat__log");
  log.setAttribute("role", "log");
  for (const t of m.turns) {
    const user = t.who === "user";
    const turn = el("div", `chat__turn chat__turn--${user ? "user" : "maya"}`, user ? t.text : undefined);
    if (!user) turn.append(renderMarkdown(t.text, { images: { kind: "chat" } }));
    turn.title = t.via;
    log.append(turn);
  }
  log.addEventListener("click", (ev) => {
    const a = (ev.target as Element).closest("a[href]");
    if (!a) return;
    ev.preventDefault();
    h.onOpenLink(a.getAttribute("href") ?? "");
  });
  root.append(log);

  if (m.status.dormant) {
    root.classList.add("chat--dormant");
    root.append(el("p", "chat__dormant", m.status.dormant));
    return root;
  }

  const p = m.status.pending;
  if (p) {
    const box = el("div", "chat__pending");
    const left = secondsLeft(p.until);
    box.append(el("span", "chat__pending-say", p.say), el("span", "chat__pending-left", left === null ? "" : `${left}s`));
    const cancel = el("button", "chat__cancel", "Cancel");
    cancel.type = "button";
    cancel.dataset.action = "window-cancel";
    cancel.addEventListener("click", () => h.onCancel());
    box.append(cancel);
    root.append(box);
  }

  const bar = el("div", "chat__bar");
  const input = el("textarea", "chat__input");
  input.name = "chat";
  input.rows = 2;
  input.placeholder = "Tell Maya what to do";
  input.value = m.draft;
  const send = () => {
    const text = input.value.trim();
    if (!text) return;
    input.value = "";
    h.onSend(text);
  };
  input.addEventListener("keydown", (ev) => composerKey(ev, input, send));
  bar.append(input);
  if (m.sendButton) {
    const b = el("button", "chat__send", "Send");
    b.type = "button";
    b.dataset.action = "chat-send";
    b.addEventListener("click", send);
    bar.append(b);
  }
  if (m.status.dot === "working") {
    const stop = el("button", "chat__stop", m.status.job ? `Stop (${m.status.job})` : "Stop");
    stop.type = "button";
    stop.dataset.action = "brain-stop";
    stop.addEventListener("click", () => h.onStop());
    bar.append(stop);
  }
  root.append(bar);
  return root;
}

/** Wires the Chat pane and the dot on the Chat tab: history, live turns and status, seen on open. */
export function initChat(opts: { sendButton?: boolean } = {}): void {
  const pane = document.getElementById("chat");
  let turns: ChatTurn[] = [];
  let status: BrainStatus = IDLE;
  let timer: number | undefined;
  let open = false;
  // Kept while the pane is read-only, so a draft survives a role change.
  let draft = "";

  const paintDot = () => {
    const dot = document.querySelector<HTMLElement>(".tab__dot");
    if (dot) dot.className = `tab__dot tab__dot--${status.dot}`;
  };

  const paint = () => {
    paintDot();
    if (!pane) return;
    const old = pane.querySelector<HTMLTextAreaElement>("textarea[name=chat]");
    const log = pane.querySelector<HTMLElement>(".chat__log");
    if (old) draft = old.value;
    const focused = !!old && document.activeElement === old;
    const atEnd = !log || log.scrollHeight - log.scrollTop - log.clientHeight < 40;
    const scroll = log?.scrollTop ?? 0;
    const fresh = renderChat({ turns, status, draft, sendButton: opts.sendButton }, {
      onSend: (text) => void invoke("chat_send", { text }).catch((e) => notSent(text, e)),
      onCancel: () => void invoke("window_cancel").catch(() => undefined),
      onStop: () => void invoke("brain_stop").catch(() => undefined),
      onOpenLink: (url) => void invoke("open_url", { url }).catch((e) => showToast(String(e))),
    });
    // The log and the turns already in it keep their nodes, so a hovered
    // code block keeps its Copy button and a selection survives.
    const shown = pane.querySelector<HTMLElement>(":scope > .chat");
    if (shown) {
      shown.className = fresh.className;
      keepEqualChildren(shown, fresh, (el) => el.classList.contains("chat__log"));
    } else pane.replaceChildren(fresh);
    const next = pane.querySelector<HTMLElement>(".chat__log");
    if (next) next.scrollTop = atEnd ? next.scrollHeight : scroll;
    if (focused) {
      const box = pane.querySelector<HTMLTextAreaElement>("textarea[name=chat]");
      box?.focus();
      box?.setSelectionRange(draft.length, draft.length);
    }
    // The countdown ticks each second while a batch waits: only its label
    // changes, so the input keeps its caret and an IME its composition.
    if (timer === undefined && status.pending?.until != null) {
      timer = window.setInterval(() => {
        if (!status.pending) {
          window.clearInterval(timer);
          timer = undefined;
          return;
        }
        if (pane) tickCountdown(pane, status.pending.until);
      }, 1000);
    } else if (timer !== undefined && !status.pending) {
      window.clearInterval(timer);
      timer = undefined;
    }
  };

  // A message the main did not take (the link is down, it refused, it did
  // not answer) says why and goes back in the box, unless a newer one is there.
  const notSent = (text: string, e: unknown) => {
    showToast(String(e));
    const box = pane?.querySelector<HTMLTextAreaElement>("textarea[name=chat]");
    if (box) {
      if (!box.value) box.value = text;
    } else if (!draft) {
      draft = text;
    }
  };

  const seen = () => void invoke("chat_seen").catch(() => undefined);

  void listen<ChatTurn>("chat", (e) => {
    forgetNewChatImages(turns, [e.payload]);
    turns = [...turns, e.payload];
    paint();
    if (open) seen();
  });
  // The phone fetched the history again (it reconnected) or emptied it (it left the main): what it holds replaces the list.
  void listen<ChatTurn[]>("chat-reset", (e) => {
    forgetNewChatImages(turns, e.payload);
    turns = e.payload;
    paint();
    if (open) seen();
  });
  void listen<BrainStatus>("brain", (e) => {
    status = e.payload;
    paint();
  });
  // makeTabs announces every switch; opening Chat means the user has read it.
  window.addEventListener("maya:tab", (ev) => {
    open = (ev as CustomEvent<string>).detail === "chat";
    if (!open) return;
    seen();
    // Painted while hidden, the log had no height to scroll: land on the latest turn now it shows.
    const log = pane?.querySelector<HTMLElement>(".chat__log");
    if (log) log.scrollTop = log.scrollHeight;
  });
  void invoke<ChatTurn[]>("chat_history").then((t) => {
    turns = t;
    paint();
  }).catch(() => undefined);
  const refresh = () =>
    void invoke<BrainStatus>("brain_status").then((s) => {
      status = s;
      paint();
    }).catch(() => undefined);
  // Live or read-only follows the role: re-read it when the settings or
  // the network change (Make main, an assistant connecting to its main).
  void listen("network", () => refresh());
  window.addEventListener("maya:config-changed", () => refresh());
  refresh();
  paint();
}
