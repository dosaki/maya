// Settings › Devices: this device, and the others in the group. Shared with
// the phone, so nothing here may import desktop-only code.

import { formatAge } from "./format";
import { pending } from "./pending";
import { promoteLines } from "./promote";
import type { NetworkStatus } from "./settings";

export interface DeviceRow {
  id: string;
  key: string;
  name: string;
  hostname: string;
  platform: string;
  address: string;
  lastSeen: number | null;
  isMain: boolean;
  isSelf: boolean;
  /** The port it was last reached on; known only for the main this Maya follows. */
  port?: number | null;
}

/** What the list needs to remember between repaints. */
export interface DevicesModel {
  /** The key of the row whose Join form is open. */
  joining: string | null;
  joinHost: string;
  joinPort: number;
  /** The assistant id awaiting a Make main confirmation. */
  promote: string | null;
  promoting: boolean;
  /** What is typed in the Relay form, so a repaint and Join's enabled state agree. The password itself is never kept here, only whether the field has one: it is read from the input when Join is pressed. */
  relayDraft?: { address: string; account: string; hasPassword: boolean };
  /** Why the last Join or Stop using the relay failed; shown in the Relay row. */
  relayError?: string | null;
  /** A Join or Stop is running: the relay's buttons and fields wait. */
  relayBusy?: boolean;
}

export interface DevicesHandlers {
  onRemoveMember(key: string): void | Promise<unknown>;
  onJoinAsk(key: string): void;
  onJoin(key: string, host: string, port: number): void | Promise<unknown>;
  onJoinCancel(): void;
  onRemoveAssistant(id: string): void | Promise<unknown>;
  onMakeMain(id: string): void;
  onMirror(id: string, on: boolean): void;
  onPromote(id: string): void | Promise<unknown>;
  onPromoteCancel(): void;
  /** Resolves true once the relay is joined (the password field is then cleared). */
  onRelayJoin?(address: string, account: string, password: string): Promise<boolean> | void;
  onRelayForget(): void | Promise<unknown>;
}

export const DEFAULT_PORT = 4127;
export const REMOVE_NEEDS_MAIN = "Connect to the main Maya to remove a device.";

const PLATFORMS: Record<string, string> = { macos: "macOS", windows: "Windows", linux: "Linux", android: "Android" };
const platformLabel = (p: string) => PLATFORMS[p] ?? p;

const MARKS: Record<string, string> = { macos: "Mac", windows: "Windows", linux: "Linux", android: "Phone" };
const markText = (p: string) => MARKS[p] ?? p;

/** A button with no listener of its own: the list's one delegated listener reads `data-*` at click time. */
function button(action: string, text: string, data: { key?: string; id?: string }, disabled = false, kind?: "quiet" | "danger" | "gold"): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = kind === "danger" ? "settings__btn settings__btn--quiet settings__btn--danger" : kind ? `settings__btn settings__btn--${kind}` : "settings__btn";
  b.dataset.action = action;
  if (data.key !== undefined) b.dataset.key = data.key;
  if (data.id !== undefined) b.dataset.id = data.id;
  if (WAITS.has(action)) b.dataset.pending = `devices-${action}:${data.key ?? data.id ?? ""}`;
  b.textContent = text;
  b.disabled = disabled;
  return b;
}

/** The buttons whose click waits on the backend; each repeats per row, so its name carries the row's key or id. */
const WAITS = new Set(["remove-member", "remove-assistant", "join-confirm", "promote-confirm"]);

/** A row; `data-row` is what a repaint matches it by, so the node survives. */
function rowEl(id: string): HTMLElement {
  const row = document.createElement("div");
  row.className = "settings__assistant settings__device";
  row.dataset.row = id;
  return row;
}

function div(cls: string, text?: string): HTMLElement {
  const d = document.createElement("div");
  d.className = cls;
  if (text !== undefined) d.textContent = text;
  return d;
}

function stateEl(text: string, tone: "on" | "main" | "off"): HTMLElement {
  const s = document.createElement("span");
  s.className = `settings__state settings__state--${tone}`;
  s.textContent = text;
  return s;
}

const RELAY_STATE: Record<string, string> = { connecting: "Connecting…", connected: "Connected", unreachable: "", loginInvalid: "Login no longer valid" };

/** What a main reads when the relay holds another Maya as the main (`relay_link::NOT_THE_MAIN`): it joins again. */
export const RELAY_NOT_THE_MAIN = "This Maya isn't the main on the relay. Join the relay again from Settings → Devices.";

function relayInput(name: string, label: string, type: string, value: string, disabled: boolean): HTMLInputElement {
  const i = document.createElement("input");
  i.type = type;
  i.name = `relay-${name}`;
  i.placeholder = label;
  i.setAttribute("aria-label", label);
  i.value = value;
  i.disabled = disabled;
  return i;
}

/** The chip of an unreachable relay: "Can't reach …" for a failure to reach it, else the error itself (update the relay or Maya, too many connections). */
const unreachableChip = (address: string, error: string) => (!error || error.startsWith("Can't reach") ? `Can't reach ${address}` : error);

const relayFilled = (d: { address: string; account: string; hasPassword: boolean }) => !!(d.address.trim() && d.account.trim() && d.hasPassword);

/** The join form's fields and its button (`label`), from the draft. While a Join or Stop runs they all wait. */
function relayForm(draft: { address: string; account: string; hasPassword: boolean }, busy: boolean, label: string): [HTMLElement, HTMLButtonElement] {
  const form = div("settings__relay-form");
  form.dataset.for = "relay-form";
  form.append(relayInput("address", "Address", "text", draft.address, busy), relayInput("account", "Account", "text", draft.account, busy), relayInput("password", "Password", "password", "", busy));
  const join = button("relay-join", busy ? "Joining…" : label, {}, !relayFilled(draft) || busy);
  join.dataset.pending = "relay-join";
  return [form, join];
}

/** The group's relay: a form to join one (main, none yet), what the main joined, or where a device goes when away. Null when there is nothing to show. */
function relayRow(net: NetworkStatus, m: DevicesModel, h: DevicesHandlers): HTMLElement | null {
  const isMain = net.role === "main";
  const info = net.relayInfo ?? (net.relay ? { address: net.relay.address, account: net.relay.account } : null);
  if (!info && !isMain) return null;
  const row = rowEl("relay");
  row.classList.add("settings__relay");
  const mark = document.createElement("span");
  mark.className = "settings__device-mark";
  mark.textContent = "Relay";
  const text = div("settings__device-text");
  const name = div("settings__device-name", "Relay");
  text.append(name);
  const extra: HTMLElement[] = [];
  let state: HTMLElement | undefined;
  const actions = div("settings__assistant-actions");
  if (!info) {
    if (!h.onRelayJoin) return null;
    const draft = (m.relayDraft ??= { address: "", account: "", hasPassword: false });
    text.append(div("settings__device-meta", "Reach the main when you are away from this network."));
    const [form, join] = relayForm(draft, !!m.relayBusy, "Join");
    extra.push(form);
    actions.append(join);
  } else if (!isMain) {
    text.append(div("settings__device-meta", `Through ${info.address} when away`));
  } else {
    text.append(div("settings__device-meta", `${info.address} · ${info.account}`));
    const st = net.relay?.state ?? "connecting";
    const error = net.relay?.error ?? "";
    const chip = st === "unreachable" ? unreachableChip(info.address, error) : RELAY_STATE[st] ?? "Connecting…";
    state = st === "connected" ? stateEl("Connected", "on") : stateEl(chip, "off");
    if (error && error !== chip && st !== "connected" && st !== "connecting") extra.push(div("settings__hint", error));
    // A login the relay no longer takes, or another Maya the main there: join again in place, the address and account as they were.
    if (h.onRelayJoin && (st === "loginInvalid" || error === RELAY_NOT_THE_MAIN)) {
      const typed = m.relayDraft && (m.relayDraft.address || m.relayDraft.account || m.relayDraft.hasPassword);
      const draft = typed ? m.relayDraft! : (m.relayDraft = { address: info.address, account: info.account, hasPassword: false });
      const [form, join] = relayForm(draft, !!m.relayBusy, "Join again");
      extra.push(form);
      actions.append(join);
    }
    const forget = button("relay-forget", "Stop using the relay", {}, !!m.relayBusy, "danger");
    forget.dataset.pending = "devices-relay-forget";
    actions.append(forget);
  }
  if (m.relayError) {
    const err = div("settings__hint settings__hint--error", m.relayError);
    err.dataset.for = "relay-error";
    extra.push(err);
  }
  text.append(...extra);
  row.append(mark, text);
  if (state) row.append(state);
  if (actions.childElementCount) row.append(actions);
  return row;
}

interface Parts {
  platform: string;
  name: string;
  badge?: string;
  /** The meta line: platform, hostname and address. */
  meta: string;
  state?: HTMLElement;
  /** Further lines in the text column (a note, the mirror switch). */
  extra?: HTMLElement[];
  actions?: HTMLElement;
}

/** The row's children, always in this order: mark, text (name, meta, extras), state, actions. */
function fill(row: HTMLElement, p: Parts, stateUnderName: boolean): void {
  const mark = document.createElement("span");
  mark.className = "settings__device-mark";
  mark.textContent = markText(p.platform);
  const text = div("settings__device-text");
  const name = div("settings__device-name");
  name.append(p.name);
  if (p.badge) {
    const badge = document.createElement("span");
    badge.className = "settings__badge";
    badge.textContent = p.badge;
    name.append(badge);
  }
  const meta = div("settings__device-meta");
  meta.append(p.meta);
  if (stateUnderName && p.state) meta.append(p.state);
  text.append(name, meta, ...(p.extra ?? []));
  row.append(mark, text);
  if (!stateUnderName && p.state) row.append(p.state);
  if (p.actions) row.append(p.actions);
}

/** The parts after a member's name: its hostname too when another device has the same name. */
function details(d: DeviceRow, clash: Set<string>): string {
  const host = clash.has(d.name.toLowerCase()) ? d.hostname : "";
  return [platformLabel(d.platform), host, d.address].filter(Boolean).join(", ");
}

function selfRow(d: DeviceRow, clash: Set<string>, thisDevice: string, under: boolean): HTMLElement {
  const row = rowEl(`self:${d.key}`);
  row.dataset.key = d.key;
  row.classList.add("settings__device--self");
  fill(row, { platform: d.platform, name: d.name, badge: thisDevice === "this phone" ? "This phone" : "This device", meta: details(d, clash), state: d.isMain ? stateEl("Main", "main") : undefined }, under);
  return row;
}

function joinForm(d: DeviceRow, m: DevicesModel): HTMLElement {
  const form = document.createElement("div");
  form.className = "settings__confirm";
  form.dataset.for = "join-form";
  form.dataset.row = `join:${d.key}`;
  const host = document.createElement("input");
  host.type = "text";
  host.name = "join-host";
  host.placeholder = "Host or address";
  host.setAttribute("aria-label", "Host or address");
  host.value = m.joinHost || d.address;
  const port = document.createElement("input");
  port.type = "number";
  port.name = "join-port";
  port.placeholder = String(DEFAULT_PORT);
  port.setAttribute("aria-label", "Port");
  port.value = String(m.joinPort || d.port || DEFAULT_PORT);
  form.append(host, port, button("join-confirm", "Join", { key: d.key }), button("join-cancel", "Cancel", { key: d.key }, false, "quiet"));
  return form;
}

function lastSeen(connected: boolean, lastSeenAt: number | null, nowMs: number): HTMLElement {
  if (connected) return stateEl("Connected", "on");
  return stateEl(lastSeenAt !== null ? `Last seen ${formatAge(lastSeenAt, nowMs)} ago` : "Never connected", "off");
}

function memberRow(d: DeviceRow, net: NetworkStatus, m: DevicesModel, nowMs: number, clash: Set<string>, under: boolean): HTMLElement[] {
  const row = rowEl(d.key);
  row.dataset.key = d.key;
  const connectedMain = d.isMain && net.assistant.connected;
  const actions = div("settings__assistant-actions");
  if (!d.isSelf && d.platform !== "android" && !connectedMain) {
    actions.append(button("join", "Join", { key: d.key }));
  }
  // Remove comes last, as it reads on screen.
  if (!d.isSelf && !d.isMain) {
    const rm = button("remove-member", "Remove", { key: d.key }, !net.assistant.connected, "danger");
    if (!net.assistant.connected) rm.title = REMOVE_NEEDS_MAIN;
    actions.append(rm);
  }
  // A main shows "Main"; when it is not connected its meta still says when it was last seen.
  const away = d.isMain && !connectedMain ? ` — ${lastSeen(false, d.lastSeen, nowMs).textContent}` : "";
  fill(row, { platform: d.platform, name: d.name, meta: details(d, clash) + away, state: d.isMain ? stateEl("Main", "main") : lastSeen(false, d.lastSeen, nowMs), actions }, under);
  const out = [row];
  if (m.joining === d.key) out.push(joinForm(d, m));
  return out;
}

function assistantRows(net: NetworkStatus, m: DevicesModel, nowMs: number, thisDevice: string, under: boolean): HTMLElement[] {
  const out: HTMLElement[] = [];
  for (const a of net.assistants) {
    const row = rowEl(a.id);
    row.dataset.id = a.id;
    const extra: HTMLElement[] = [];
    if (a.note) {
      const note = div("settings__hint", a.note);
      note.dataset.for = "assistant-note";
      extra.push(note);
    }
    if (a.wantsMirror || a.mirror) {
      const sw = document.createElement("label");
      sw.className = "settings__device-extra";
      const box = document.createElement("input");
      box.type = "checkbox";
      box.className = "settings__toggle";
      box.dataset.action = "mirror";
      box.dataset.id = a.id;
      box.setAttribute("aria-label", "Sees and controls all sessions");
      box.checked = !!a.mirror;
      box.disabled = m.promoting;
      sw.append(box, document.createTextNode("Sees and controls all sessions"));
      extra.push(sw);
    }
    const actions = div("settings__assistant-actions");
    if (a.connected && a.canLead && !(a.wantsMirror || a.mirror)) {
      actions.append(button("make-main", "Make main", { id: a.id }, m.promoting));
    }
    actions.append(button("remove-assistant", "Remove", { id: a.id }, m.promoting, "danger"));
    fill(row, { platform: a.platform, name: a.name, meta: [platformLabel(a.platform), a.address].filter(Boolean).join(", "), state: lastSeen(a.connected, a.lastSeen, nowMs), extra, actions }, under);
    out.push(row);
    if (m.promote === a.id) {
      const confirm = document.createElement("div");
      confirm.className = "settings__confirm";
      confirm.dataset.for = "promote-confirm";
      confirm.dataset.row = `promote:${a.id}`;
      for (const line of promoteLines(net.assistants, a.id, thisDevice)) {
        const p = document.createElement("p");
        p.textContent = line;
        confirm.append(p);
      }
      confirm.append(
        button("promote-confirm", m.promoting ? "Handing over…" : "Make main", { id: a.id }, m.promoting, "gold"),
        button("promote-cancel", "Cancel", { id: a.id }, m.promoting),
      );
      out.push(confirm);
    }
  }
  return out;
}

/**
 * The list's only listeners. A repaint may keep the first render's root (so
 * its rows keep :hover), so nothing here depends on a render: `h` must stay
 * the same object, and everything else is read from the DOM at event time.
 */
const drafts = new WeakMap<HTMLElement, (d: { address: string; account: string; hasPassword: boolean }) => void>();

function delegate(list: HTMLElement, h: DevicesHandlers): void {
  list.addEventListener("click", (e) => {
    const b = (e.target as Element).closest<HTMLButtonElement>("button[data-action]");
    if (!b || b.disabled || !list.contains(b)) return;
    const { action, key = "", id = "" } = b.dataset;
    const wait = (fn: () => unknown) => void pending.run(b.dataset.pending, async () => { await fn(); });
    switch (action) {
      case "remove-member": return wait(() => h.onRemoveMember(key));
      case "join": return h.onJoinAsk(key);
      case "join-cancel": return h.onJoinCancel();
      case "join-confirm": {
        const form = b.closest("[data-for=join-form]");
        const host = form?.querySelector<HTMLInputElement>("input[name=join-host]")?.value.trim() ?? "";
        const port = Math.floor(Number(form?.querySelector<HTMLInputElement>("input[name=join-port]")?.value)) || DEFAULT_PORT;
        return wait(() => h.onJoin(key, host, port));
      }
      case "remove-assistant": return wait(() => h.onRemoveAssistant(id));
      case "make-main": return h.onMakeMain(id);
      case "promote-confirm": return wait(() => h.onPromote(id));
      case "promote-cancel": return h.onPromoteCancel();
      case "relay-forget": return void pending.run("devices-relay-forget", async () => { await h.onRelayForget(); });
      case "relay-join": {
        const form = b.closest(".settings__relay");
        const field = (n: string) => form?.querySelector<HTMLInputElement>(`input[name=relay-${n}]`);
        const address = field("address")?.value.trim() ?? "";
        const account = field("account")?.value.trim() ?? "";
        const password = field("password")?.value ?? "";
        const done = pending.run("relay-join", async () => (await h.onRelayJoin?.(address, account, password)) === true);
        void done.then((ok) => {
          const pw = field("password");
          if (ok && pw) {
            pw.value = "";
            pw.dispatchEvent(new Event("input", { bubbles: true }));
          }
        });
        return;
      }
    }
  });
  // Typing keeps the draft and Join's enabled state in step; the model is read at event time.
  list.addEventListener("input", (e) => {
    const i = e.target;
    if (!(i instanceof HTMLInputElement) || !i.name.startsWith("relay-")) return;
    const form = i.closest(".settings__relay");
    const val = (n: string) => form?.querySelector<HTMLInputElement>(`input[name=relay-${n}]`)?.value ?? "";
    const draft = { address: val("address"), account: val("account"), hasPassword: val("password") !== "" };
    const join = form?.querySelector<HTMLButtonElement>("button[data-action=relay-join]");
    // The fields are disabled while a Join or Stop runs: Join waits with them.
    if (join) join.disabled = !relayFilled(draft) || i.disabled;
    drafts.get(list)?.(draft);
  });
  list.addEventListener("change", (e) => {
    const box = e.target;
    if (box instanceof HTMLInputElement && box.dataset.action === "mirror") h.onMirror(box.dataset.id ?? "", box.checked);
  });
}

/**
 * The device list: this device first, then, on a main, its paired devices
 * (with Remove, Make main and the phone's switch) or, on any other device,
 * the other members of the group. `thisDevice` is how a hand-over names
 * this machine ("this Mac"); `opts.stateUnderName` puts each row's state
 * in its meta line (the phone).
 */
export function renderDevices(net: NetworkStatus, m: DevicesModel, h: DevicesHandlers, nowMs: number, thisDevice = "this device", opts: { stateUnderName?: boolean } = {}): HTMLElement {
  const under = !!opts.stateUnderName;
  const list = document.createElement("div");
  list.className = "settings__assistants settings__devices";
  list.dataset.row = "devices-list";
  const devices = net.devices ?? [];
  const self = devices.find((d) => d.isSelf);
  const seen = new Set<string>();
  const clash = new Set<string>();
  for (const d of devices) {
    const name = d.name.toLowerCase();
    if (seen.has(name)) clash.add(name);
    seen.add(name);
  }
  if (self) list.append(selfRow(self, clash, thisDevice, under));
  const relay = relayRow(net, m, h);
  if (relay) list.append(relay);
  // The first render's listener writes into the model it was given; a repaint that keeps this list keeps that one.
  drafts.set(list, (d) => { m.relayDraft = d; });
  if (net.role === "main") list.append(...assistantRows(net, m, nowMs, thisDevice, under));
  else for (const d of devices) if (!d.isSelf) list.append(...memberRow(d, net, m, nowMs, clash, under));
  delegate(list, h);
  return list;
}
