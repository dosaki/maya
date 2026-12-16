import { invoke } from "@tauri-apps/api/core";
import { showToast } from "./toast";
import { pending } from "./pending";
import { openStarted } from "./nativeopen";
import { composerKey, sendShortcut } from "./keys";
import { hasLocalMachine, initialChoices, machineChoices, type MachineChoice, type MachineInfo } from "./machines";
import { brainChoice, defaultAgent } from "./brain";
import { renderTerminalPick } from "./terminalpick";
import { agentOptions, agentValue, fillAgentSelect, parseAgentValue } from "./agent-picker";
import { openCustomAgentForm } from "./custom-agent-form";
import { sendable, sessionLabel } from "./session-fit";
import type { Card, CustomAgent, Harness, NewSessionTerminal, TerminalChoices } from "./types";

/** Choices for a new session; "" means "use the agent's default". */
export interface SessionOptions {
  model: string;
  effort: string;
  mode: string;
}

/** Value/label pairs, in the order the dropdowns show them. */
export const MODEL_CHOICES: [string, string][] = [["fable", "Fable"], ["opus", "Opus"], ["sonnet", "Sonnet"], ["haiku", "Haiku"]];
export const EFFORT_CHOICES: [string, string][] = ["low", "medium", "high", "xhigh", "max"].map((v) => [v, v]);
export const MODE_CHOICES: [string, string][] = ["manual", "acceptEdits", "plan", "auto", "dontAsk", "bypassPermissions"].map((v) => [v, v]);

export interface ModelInfo {
  id: string;
  label: string;
  /** The efforts this model takes; empty when they are the agent's. */
  efforts: string[];
}

/** One agent a machine can start, as `list_agents` reports it. */
export interface AgentInfo {
  harness: Harness;
  models: ModelInfo[];
  /** With the Default model: the efforts every model takes. */
  efforts: string[];
  modes: string[];
}

/** What Start sends: the agent, the name ("" for none), whether to use a new worktree and its options. */
export type StartChoices = SessionOptions & { agent: Harness; name: string; worktree: boolean; terminal?: NewSessionTerminal; /** The id of the custom agent to start, when the pick is one. */ custom?: string };

/** Claude Code as Maya always knows it, before or without a listing. */
export const CLAUDE_AGENT: AgentInfo = {
  harness: "claude-code",
  models: MODEL_CHOICES.map(([id, label]) => ({ id, label, efforts: [] })),
  efforts: EFFORT_CHOICES.map(([v]) => v),
  modes: MODE_CHOICES.map(([v]) => v),
};

type OptionField = { name: keyof SessionOptions; label: string; choices: [string, string][] };

/** The option fields `agent` has, for the chosen `model`; fields without choices are left out. */
export function optionFields(agent: AgentInfo, model: string): OptionField[] {
  const chosen = agent.models.find((m) => m.id === model);
  const efforts = chosen && chosen.efforts.length > 0 ? chosen.efforts : agent.efforts;
  const fields: OptionField[] = [
    { name: "model", label: "Model", choices: agent.models.map((m) => [m.id, m.label]) },
    { name: "effort", label: "Effort", choices: efforts.map((v) => [v, v]) },
    { name: "mode", label: "Mode", choices: agent.modes.map((v) => [v, v]) },
  ];
  return fields.filter((f) => f.choices.length > 0);
}

/** A labelled select with a "Default" (empty) entry first. */
export function renderChoice(name: string, label: string, choices: [string, string][], value: string, first = "Default"): HTMLLabelElement {
  const field = el("label", "newsession__field");
  field.append(el("span", "newsession__label", label));
  const select = el("select", "newsession__select");
  select.name = name;
  const def = document.createElement("option");
  def.value = "";
  def.textContent = first;
  select.append(def);
  for (const [v, text] of choices) {
    const o = document.createElement("option");
    o.value = v;
    o.textContent = text;
    select.append(o);
  }
  select.value = choices.some(([v]) => v === value) ? value : "";
  field.append(select);
  return field;
}

export type { MachineChoice } from "./machines";

/** What a form opened from a My Work item starts with: its prompt, and where it came from. */
export interface NewSessionPreset {
  prompt: string;
  /** The machine the item came from, by name; null when not known. */
  machine: string | null;
  /** The folder the item came from, as that machine wrote it; null when not known. */
  path: string | null;
  /** Running sessions the prompt can go to instead of a new one. */
  sendTo?: SendTo;
}

/** The running sessions a form offers, with what to call (and do for) a new one. */
export interface SendTo {
  /** In the order offered: the fitting one first. */
  sessions: Card[];
  /** The session chosen at open; null for new. */
  picked: string | null;
  /** Maya's check in flight; its answer replaces `picked` when it names a listed, preselectable session. */
  check?: Promise<{ session: string; why: string } | null>;
  /** "New session", or "New review session" for a review. */
  newLabel: string;
  /** Instead of starting a session, New does this (the review's own start). */
  onNew?: () => void;
}

/** The session `id` names in `sendTo`, when it may be chosen for the user. */
function preselectable(sendTo: SendTo, id: string | null): Card | null {
  const card = id ? sendTo.sessions.find((c) => c.sessionId === id) : undefined;
  return card && sendable(card).preselect ? card : null;
}

/** The offered folder `path` is in: its last segment (split at / or \) that `dirs` lists. */
export function folderFor(path: string, dirs: string[]): string | null {
  const parts = path.split(/[\\/]/).filter(Boolean);
  for (let i = parts.length - 1; i >= 0; i--) if (dirs.includes(parts[i])) return parts[i];
  return null;
}

/** The machine choice named `name`, when one is offered (never this computer's ""). */
export function presetMachine(name: string | null, choices: MachineChoice[]): string | null {
  if (!name) return null;
  return choices.find((c) => c.value === name)?.value ?? null;
}

export interface NewSessionModel {
  dirs: string[];
  dir: string | null;
  /** Other folder… is chosen: the session starts in `typedDir`, not a listed folder. */
  otherDir?: boolean;
  /** The path in Other folder…'s box, kept while another choice is shown. */
  typedDir?: string;
  prompt: string;
  options: Partial<SessionOptions>;
  status: { ok: boolean; text: string } | null;
  busy: boolean;
  needsSetup: boolean;
  /** No assistant is connected and this machine runs no sessions: the form gives way to "Pair an assistant first." */
  noMachines?: boolean;
  /** Set once a start succeeded: the prompt is spent and must not come back as a draft. */
  done?: boolean;
  /** "This Mac" first, then each connected assistant. */
  machines: MachineChoice[];
  /** The chosen machine's value; "" is this Mac. */
  machine: string;
  /** The chosen machine's agents, Claude Code first. */
  agents: AgentInfo[];
  agent: Harness;
  /** The picked custom agent's id, from `customAgents`; absent for a built-in agent. */
  custom?: string;
  /** The chosen machine's custom agents, as its listing gave them; none from an older Maya. */
  customAgents?: CustomAgent[];
  /** "Custom…" is offered: only on this machine, never on the phone. */
  allowNew?: boolean;
  /** The machine's Maya takes names (an older one does not). */
  names: boolean;
  /** The machine can start a session in a new worktree (an older one cannot). */
  worktrees: boolean;
  /** New worktree is ticked. */
  worktree: boolean;
  /** The machine's agent listing has landed: until then Start waits, so a prompt cannot run under a provisional agent. */
  agentsLoaded: boolean;
  /** Opened from an item that names a machine, and the machine list has not come yet: Start waits, so it cannot start here by mistake. */
  findingMachine?: boolean;
  name: string;
  /** Where the machine can open a session; null when its Maya is too old to say, and then no pick is offered. */
  terminals: TerminalChoices | null;
  /** The pick; null until the user (or the machine's default) sets it. */
  terminal: NewSessionTerminal | null;
  /** Running sessions offered first, under Send to. */
  sendTo?: SendTo;
  /** The chosen session's id; null (or absent) for a new session. */
  sendTarget?: string | null;
  /** Maya's check is in flight: the button waits for it, until the user changes Send to. */
  checking?: boolean;
  /** Why Maya's check chose the session, shown under Send to. */
  checkWhy?: string;
  /** The user changed Send to: a late check leaves it alone. */
  sendTouched?: boolean;
}

export interface NewSessionHandlers {
  onStart(machine: string, dir: string | null, prompt: string, choices: StartChoices): void;
  onClose(): void;
  onOpenSettings(): void;
  onMachine(machine: string): void;
  /** An agent was picked: a built-in one, or custom agent `custom` of kind `agent`. */
  onAgent(agent: Harness, custom?: string): void;
  /** "Custom…" was picked: the select is back on the previous agent while the form is open. */
  onNewCustom?(): void;
  /** The model changed: Codex's efforts depend on it. */
  onModel(model: string): void;
  /** Send to changed: a session's id, or null for new. */
  onSendTo?(target: string | null): void;
  /** Send pressed with a session chosen. */
  onSend?(sessionId: string, prompt: string): void;
  /** Start pressed on New when the item has its own start (a review's). */
  onNew?(): void;
}

interface StartResult {
  dir: string;
  how: "chosen" | "classifier" | "fallback";
  /** The terminal's name for the new session, where it has names (tmux). */
  terminal?: string;
  /** The Native terminal the session runs in, opened at once; null in a terminal app. */
  nativeTerm?: number | null;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
}

function renderNoMachines(h: { onOpenSettings(): void }): HTMLElement {
  const setup = el("div", "modal__setup");
  setup.append(el("p", "", "Pair an assistant first."));
  const open = el("button", "card__btn card__btn--primary", "Open Network");
  open.type = "button";
  open.dataset.action = "open-settings";
  open.addEventListener("click", () => h.onOpenSettings());
  setup.append(open);
  return setup;
}

/**
 * What to do when the chosen machine has no folders to offer: on this Mac,
 * set the projects directory here; on an assistant, set it over there.
 */
function renderSetup(m: { machine: string; machines: MachineChoice[] }, h: { onOpenSettings(): void }): HTMLElement {
  const setup = el("div", "modal__setup");
  if (m.machine !== "") {
    const name = m.machines.find((mm) => mm.value === m.machine)?.name ?? m.machine;
    setup.append(el("p", "", `Set a projects directory in Settings on ${name}. Its subfolders become the choices here.`));
    return setup;
  }
  setup.append(el("p", "", "Set a projects directory in Settings first. Its subfolders become the choices here."));
  const open = el("button", "card__btn card__btn--primary", "Open Settings");
  open.type = "button";
  open.dataset.action = "open-settings";
  open.addEventListener("click", () => h.onOpenSettings());
  setup.append(open);
  return setup;
}

export function renderNewSession(m: NewSessionModel, h: NewSessionHandlers): HTMLElement {
  const root = el("div", "modal");
  const backdrop = el("div", "modal__backdrop");
  backdrop.addEventListener("click", () => h.onClose());
  const panel = el("section", "modal__panel modal__panel--compact");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-modal", "true");

  const head = el("header", "modal__head");
  const titles = el("div", "modal__titles");
  titles.append(el("h2", "modal__title", "New session"));
  const close = el("button", "modal__close", "×");
  close.type = "button";
  close.dataset.action = "close";
  close.setAttribute("aria-label", "Close");
  close.addEventListener("click", () => h.onClose());
  head.append(titles, close);
  panel.append(head);

  const form = el("div", "newsession");

  if (m.sendTo) {
    form.append(renderSendTo(m, m.sendTo, h));
    const target = m.sendTarget ? m.sendTo.sessions.find((c) => c.sessionId === m.sendTarget) : undefined;
    // A review starts its own way: none of the new-session fields apply.
    const own = !target && m.sendTo.onNew;
    if (target || own) {
      form.append(target ? renderSendForm(m, target, h) : renderOwnStart(m, h));
      panel.append(form);
      const status = statusOf(m);
      if (status) panel.append(status);
      root.append(backdrop, panel);
      return root;
    }
  }

  // The picker comes first, so a machine without folders can still be left for another.
  if (m.machines.length > 1 || (!hasLocalMachine() && m.machines.length > 0)) {
    const machineLabel = el("label", "newsession__field");
    machineLabel.append(el("span", "newsession__label", "Machine"));
    const machineSelect = el("select", "newsession__select");
    machineSelect.name = "machine";
    for (const mm of m.machines) {
      const o = document.createElement("option");
      o.value = mm.value;
      o.textContent = mm.name;
      machineSelect.append(o);
    }
    machineSelect.value = m.machine;
    machineSelect.addEventListener("change", () => h.onMachine(machineSelect.value));
    machineLabel.append(machineSelect);
    form.append(machineLabel);
  }

  if (m.noMachines) {
    // Send to stays, so another session can still be chosen.
    if (form.childElementCount > 0) panel.append(form);
    panel.append(renderNoMachines(h));
    root.append(backdrop, panel);
    return root;
  }

  if (m.needsSetup) {
    if (form.childElementCount > 0) panel.append(form);
    panel.append(renderSetup(m, h));
    root.append(backdrop, panel);
    return root;
  }

  const customAgents = m.customAgents ?? [];
  const customPick = m.custom ? customAgents.find((c) => c.id === m.custom) : undefined;
  const agent = agentInfoFor(m.agents, m.agent, !!customPick);
  const options = agentOptions(m.agents, customAgents, !!m.allowNew);
  // One agent is no choice: the field shows only when there is more, Custom… counting.
  let agentLabel: HTMLLabelElement | null = null;
  if (options.length > 1) {
    agentLabel = el("label", "newsession__field");
    agentLabel.append(el("span", "newsession__label", "Agent"));
    const agentSelect = el("select", "newsession__select");
    agentSelect.name = "agent";
    const shown = agentValue(agent.harness, customPick?.id);
    fillAgentSelect(agentSelect, options, shown);
    agentSelect.addEventListener("change", () => {
      const v = agentSelect.options[agentSelect.selectedIndex]?.value ?? shown;
      const choice = parseAgentValue(v, customAgents);
      if (choice === "new") {
        // The pick stays what it was until a saved agent replaces it.
        fillAgentSelect(agentSelect, options, shown);
        h.onNewCustom?.();
        return;
      }
      if (choice.custom) h.onAgent(choice.agent, choice.custom);
      else h.onAgent(choice.agent);
    });
    agentLabel.append(agentSelect);
    // Ruling: the backend keeps a config folder only when its sessions will not show.
    if (customPick?.configDir) agentLabel.append(el("p", "newsession__hint newsession__board-note", `Sessions started with ${customPick.command} won't show on the board yet.`));
  }

  const remoteMachine = m.machine !== "";
  // Maya cannot choose on a remote machine: a folder is always picked there.
  if (remoteMachine && !m.dir && !m.otherDir && m.dirs.length > 0) m.dir = m.dirs[0];
  const dirLabel = el("label", "newsession__field");
  dirLabel.append(el("span", "newsession__label", "Directory"));
  const select = el("select", "newsession__select");
  select.name = "dir";
  const auto = document.createElement("option");
  auto.value = "";
  auto.textContent = "Let Maya choose";
  auto.disabled = remoteMachine;
  select.append(auto);
  for (const d of m.dirs) {
    const o = document.createElement("option");
    o.value = d;
    o.textContent = d;
    select.append(o);
  }
  // Last, so it never takes the place of a folder; told apart by its mark, not its value.
  const otherOption = document.createElement("option");
  otherOption.value = "";
  otherOption.textContent = "Other folder…";
  otherOption.dataset.other = "true";
  select.append(otherOption);
  if (m.otherDir) otherOption.selected = true;
  else select.value = m.dir ?? "";
  const isOther = () => select.options[select.selectedIndex]?.dataset.other === "true";
  const pathInput = el("input", "newsession__select");
  pathInput.name = "dirPath";
  pathInput.type = "text";
  pathInput.spellcheck = false;
  pathInput.autocomplete = "off";
  pathInput.setAttribute("autocapitalize", "off");
  pathInput.placeholder = "~/projects/app";
  pathInput.value = m.typedDir ?? "";
  const machineName = m.machines.find((mm) => mm.value === m.machine)?.name ?? m.machine;
  const pathHint = el("p", "newsession__hint", remoteMachine ? `A full path on ${machineName}, starting with / or ~.` : "A full path, starting with / or ~.");
  // The box is in the form only while Other folder… is chosen.
  const showPath = () => {
    if (isOther()) {
      if (!pathInput.isConnected) select.after(pathInput, pathHint);
    } else {
      pathInput.remove();
      pathHint.remove();
    }
  };
  dirLabel.append(select);
  showPath();
  if (remoteMachine) dirLabel.append(el("p", "newsession__hint", "Maya can't choose for you on a remote machine; pick a folder."));

  // An older Maya over there would ignore a name, so it is not offered.
  let nameInput: HTMLInputElement | null = null;
  let nameLabel: HTMLLabelElement | null = null;
  if (m.names) {
    nameLabel = el("label", "newsession__field");
    nameLabel.append(el("span", "newsession__label", "Name"));
    nameInput = el("input", "newsession__select");
    nameInput.name = "name";
    nameInput.type = "text";
    nameInput.maxLength = 60;
    nameInput.placeholder = "Optional; the agent names it otherwise";
    nameInput.value = m.name;
    nameLabel.append(nameInput);
  }

  const promptLabel = el("label", "newsession__field");
  promptLabel.append(el("span", "newsession__label", "Prompt"));
  const ta = el("textarea", "modal__input");
  ta.name = "prompt";
  ta.rows = 5;
  ta.placeholder = `What should this session do? (${sendShortcut()} to start)`;
  ta.value = m.prompt;
  promptLabel.append(ta);

  const optionRow = el("div", "newsession__options");
  const optionSelects: [keyof SessionOptions, HTMLSelectElement][] = [];
  for (const f of optionFields(agent, m.options.model ?? "")) {
    const field = renderChoice(f.name, f.label, f.choices, m.options[f.name] ?? "");
    const sel = field.querySelector("select")!;
    if (f.name === "model") sel.addEventListener("change", () => h.onModel(sel.value));
    optionSelects.push([f.name, sel]);
    optionRow.append(field);
  }

  // An older Maya over there would ignore the option, so it is not offered.
  let worktreeBox: HTMLInputElement | null = null;
  let worktreeLabel: HTMLLabelElement | null = null;
  let worktreeWarning: HTMLParagraphElement | null = null;
  if (m.worktrees) {
    worktreeLabel = el("label", "newsession__check");
    worktreeBox = el("input", "");
    worktreeBox.name = "worktree";
    worktreeBox.type = "checkbox";
    worktreeBox.checked = m.worktree;
    worktreeLabel.append(worktreeBox, "New worktree");
    const box = worktreeBox;
    const warn = () => {
      if (box.checked && !worktreeWarning) {
        worktreeWarning = el("p", "newsession__hint newsession__warning", "Once this session is closed, Maya cannot resume it from the Resume list. Resume it from its folder with the agent.");
        worktreeLabel!.after(worktreeWarning);
      } else if (!box.checked && worktreeWarning) {
        worktreeWarning.remove();
        worktreeWarning = null;
      }
    };
    box.addEventListener("change", warn);
    warn();
  }
  const terminalLabelEl = m.terminals ? renderTerminalPick(m.terminals, m.terminal) : null;
  const terminalSelect = terminalLabelEl?.querySelector("select") ?? null;
  const readChoices = (): StartChoices => {
    const o: StartChoices = { agent: agent.harness, name: nameInput?.value.trim() ?? "", model: "", effort: "", mode: "", worktree: worktreeBox?.checked ?? false };
    if (customPick) o.custom = customPick.id;
    for (const [name, sel] of optionSelects) o[name] = sel.value;
    if (terminalSelect) o.terminal = terminalSelect.value as NewSessionTerminal;
    return o;
  };

  const start = el("button", "card__btn card__btn--primary", m.busy ? "Starting…" : "Start");
  start.type = "button";
  start.dataset.action = "start";
  start.dataset.pending = "new-start";
  if (!m.agentsLoaded) start.title = "Finding the agents on this machine…";
  if (m.findingMachine) start.title = "Finding the item's machine…";
  const sync = () => {
    const noFolder = isOther() ? pathInput.value.trim() === "" : remoteMachine && select.value === "";
    start.disabled = m.busy || waitsForCheck(m) || !m.agentsLoaded || !!m.findingMachine || ta.value.trim() === "" || noFolder;
  };
  const tryStart = () => {
    if (start.disabled) return;
    const prompt = ta.value.trim();
    if (!prompt) return;
    h.onStart(m.machine, isOther() ? pathInput.value.trim() : select.value || null, prompt, readChoices());
  };
  ta.addEventListener("input", sync);
  pathInput.addEventListener("input", sync);
  pathInput.addEventListener("keydown", (ev) => composerKey(ev, pathInput, tryStart));
  select.addEventListener("change", () => {
    showPath();
    sync();
    if (isOther()) pathInput.focus();
  });
  ta.addEventListener("keydown", (ev) => composerKey(ev, ta, tryStart));
  const name = nameInput;
  name?.addEventListener("keydown", (ev) => composerKey(ev, name, tryStart));
  start.addEventListener("click", tryStart);
  sync();

  const actions = el("div", "newsession__actions");
  actions.append(start);
  const fields: (HTMLElement | null)[] = [agentLabel, terminalLabelEl, dirLabel, optionRow, worktreeLabel, worktreeWarning, nameLabel, promptLabel, actions];
  form.append(...fields.filter((n): n is HTMLElement => n !== null));
  panel.append(form);
  const status = statusOf(m);
  if (status) panel.append(status);

  root.append(backdrop, panel);
  return root;
}

/**
 * The agent whose options the form shows: the listed `harness`, else Claude
 * Code. A custom agent whose kind this machine does not list has no options
 * to offer but is still that kind.
 */
function agentInfoFor(agents: AgentInfo[], harness: Harness, custom: boolean): AgentInfo {
  const listed = agents.find((a) => a.harness === harness);
  if (listed) return listed;
  if (!custom) return agents[0] ?? CLAUDE_AGENT;
  return harness === "claude-code" ? CLAUDE_AGENT : { harness, models: [], efforts: [], modes: [] };
}

/** Maya's check runs and still decides: once the user has changed Send to, nothing waits for it. */
function waitsForCheck(m: NewSessionModel): boolean {
  return !!m.checking && !m.sendTouched;
}

/** The status line: the last outcome, else Maya's check while it runs. */
function statusOf(m: NewSessionModel): HTMLElement | null {
  const s = m.status ?? (waitsForCheck(m) ? { ok: true, text: "Maya is checking…" } : null);
  return s ? el("div", `modal__status modal__status--${s.ok ? "ok" : "error"}`, s.text) : null;
}

/** The Send to field: each running session, then a new one; the chosen session's hints under it. */
function renderSendTo(m: NewSessionModel, sendTo: SendTo, h: NewSessionHandlers): HTMLLabelElement {
  const field = el("label", "newsession__field");
  field.append(el("span", "newsession__label", "Send to"));
  const select = el("select", "newsession__select");
  select.name = "sendTo";
  for (const c of sendTo.sessions) {
    const o = document.createElement("option");
    o.value = c.sessionId;
    o.textContent = sessionLabel(c);
    const s = sendable(c);
    o.disabled = !s.enabled;
    if (s.hint) o.title = s.hint;
    select.append(o);
  }
  const fresh = document.createElement("option");
  fresh.value = "";
  fresh.textContent = sendTo.newLabel;
  select.append(fresh);
  select.value = m.sendTarget ?? "";
  select.addEventListener("change", () => h.onSendTo?.(select.value || null));
  field.append(select);
  const chosen = sendTo.sessions.find((c) => c.sessionId === m.sendTarget);
  if (chosen && m.checkWhy) field.append(el("p", "newsession__hint", m.checkWhy));
  const hint = chosen ? sendable(chosen).hint : "";
  if (hint) field.append(el("p", "newsession__hint", hint));
  return field;
}

/** With a session chosen: only the prompt and Send, since the session already has the rest. */
function renderSendForm(m: NewSessionModel, target: Card, h: NewSessionHandlers): DocumentFragment {
  const promptLabel = el("label", "newsession__field");
  promptLabel.append(el("span", "newsession__label", "Prompt"));
  const ta = el("textarea", "modal__input");
  ta.name = "prompt";
  ta.rows = 5;
  ta.placeholder = `What should this session do? (${sendShortcut()} to send)`;
  ta.value = m.prompt;
  promptLabel.append(ta);
  const send = el("button", "card__btn card__btn--primary", m.busy ? "Sending…" : "Send");
  send.type = "button";
  send.dataset.action = "send";
  send.dataset.pending = "new-send";
  if (waitsForCheck(m)) send.title = "Maya is checking…";
  const sync = () => {
    send.disabled = m.busy || waitsForCheck(m) || ta.value.trim() === "";
  };
  const trySend = () => {
    if (send.disabled) return;
    const prompt = ta.value.trim();
    if (prompt) h.onSend?.(target.sessionId, prompt);
  };
  ta.addEventListener("input", sync);
  ta.addEventListener("keydown", (ev) => composerKey(ev, ta, trySend));
  send.addEventListener("click", trySend);
  sync();
  const actions = el("div", "newsession__actions");
  actions.append(send);
  const out = document.createDocumentFragment();
  out.append(promptLabel, actions);
  return out;
}

/** New with the item's own start: only a Start button, held while Maya checks. */
function renderOwnStart(m: NewSessionModel, h: NewSessionHandlers): HTMLElement {
  const start = el("button", "card__btn card__btn--primary", "Start");
  start.type = "button";
  start.dataset.action = "start";
  start.dataset.pending = "new-start";
  start.disabled = m.busy || waitsForCheck(m);
  if (waitsForCheck(m)) start.title = "Maya is checking…";
  start.addEventListener("click", () => {
    if (!start.disabled) h.onNew?.();
  });
  const actions = el("div", "newsession__actions");
  actions.append(start);
  return actions;
}

/** The open form; `preset` when it was opened from a My Work item, which keeps it off the + draft. */
let current: { model: NewSessionModel; keyHandler: (e: KeyboardEvent) => void; preset: NewSessionPreset | null } | null = null;
let draft = "";
let draftName = "";
/** Other folder…'s last path; like the options it outlives a start. */
let typedDir = "";
/** The last options per agent; unlike the prompt they are kept after a start. */
const lastOptions: Partial<Record<Harness, SessionOptions>> = {};
const EMPTY: SessionOptions = { model: "", effort: "", mode: "" };
const optionsFor = (a: Harness): SessionOptions => ({ ...EMPTY, ...lastOptions[a] });

/**
 * The options on screen, a field the agent lacks reading "" (Grok has no
 * Effort); null when none are shown, as on the setup hint.
 */
function readOptionsFrom(host: ParentNode): SessionOptions | null {
  const sel = (name: string) => host.querySelector<HTMLSelectElement>(`select[name=${name}]`);
  const model = sel("model");
  const effort = sel("effort");
  const mode = sel("mode");
  if (!model && !effort && !mode) return null;
  return { model: model?.value ?? "", effort: effort?.value ?? "", mode: mode?.value ?? "" };
}

/** Keeps what the person typed or chose under the agent it was shown for. */
function saveOptions(host: ParentNode, agent: Harness): void {
  const opts = readOptionsFrom(host);
  if (opts) lastOptions[agent] = opts;
}

function startedText(r: StartResult): string {
  const name = r.dir.split("/").filter(Boolean).pop() ?? r.dir;
  if (r.how === "chosen") return `Started in ${name}`;
  if (r.how === "classifier") return `Started in ${name} (chosen by Maya)`;
  return `Started in ${name} (no clear match, so the projects directory itself)`;
}

/** Reads what is on screen back into the model, so a repaint keeps it. */
function capture(): void {
  const host = document.getElementById("modal-host");
  if (!host || !current) return;
  const m = current.model;
  const ta = host.querySelector<HTMLTextAreaElement>("textarea[name=prompt]");
  if (ta && !m.done) m.prompt = ta.value;
  const name = host.querySelector<HTMLInputElement>("input[name=name]");
  if (name && !m.done) m.name = name.value;
  const worktree = host.querySelector<HTMLInputElement>("input[name=worktree]");
  if (worktree) m.worktree = worktree.checked;
  const sel = host.querySelector<HTMLSelectElement>("select[name=dir]");
  if (sel) {
    m.otherDir = sel.options[sel.selectedIndex]?.dataset.other === "true";
    m.dir = m.otherDir ? null : sel.value || null;
  }
  const path = host.querySelector<HTMLInputElement>("input[name=dirPath]");
  if (path) m.typedDir = typedDir = path.value;
  const sendTo = host.querySelector<HTMLSelectElement>("select[name=sendTo]");
  if (sendTo) m.sendTarget = sendTo.value || null;
  const terminal = host.querySelector<HTMLSelectElement>("select[name=terminal]");
  if (terminal) m.terminal = terminal.value as NewSessionTerminal;
  saveOptions(host, m.agent);
  m.options = optionsFor(m.agent);
}

function repaint(): void {
  const host = document.getElementById("modal-host");
  if (!host || !current) return;
  // A repaint replaces every field; the one being used must keep the focus
  // (and the caret), or a late reply sends the next keystrokes to the Prompt.
  const active = document.activeElement;
  // A field in the Custom agent form over this one keeps the focus. (The
  // button that opened this form, also outside it, does not: the Prompt takes it.)
  const outside = active instanceof HTMLElement && !host.contains(active) && active.closest(".customagent") !== null;
  const focused = active instanceof HTMLElement && host.contains(active) ? active.getAttribute("name") : null;
  const caret = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? [active.selectionStart, active.selectionEnd] : null;
  host.replaceChildren(
    renderNewSession(current.model, {
      onStart: (machine, dir, prompt, choices) => void start(machine, dir, prompt, choices),
      onNew: () => {
        const onNew = current?.model.sendTo?.onNew;
        if (!onNew) return;
        // Closed first, so a review that opens its own window is not wiped by this one closing.
        closeNewSession();
        onNew();
      },
      onSendTo: (target) => {
        if (!current) return;
        capture();
        const m = current.model;
        m.sendTarget = target;
        m.sendTouched = true;
        m.checkWhy = "";
        repaint();
      },
      onSend: (sessionId, prompt) => void send(sessionId, prompt),
      onClose: closeNewSession,
      onOpenSettings: () => {
        closeNewSession();
        document.querySelector<HTMLElement>("[data-tab=settings]")?.click();
      },
      onMachine: (machine) => void chooseMachine(machine),
      onAgent: (agent, custom) => {
        if (!current) return;
        capture();
        current.model.agent = agent;
        current.model.custom = custom;
        current.model.options = optionsFor(agent);
        // Not paint(): the selects on screen belong to the old agent.
        repaint();
      },
      onNewCustom: () => void addCustomAgent(),
      onModel: () => paint(),
    }),
  );
  pending.apply(host);
  if (outside) return;
  const again = focused ? host.querySelector<HTMLElement>(`[name="${focused}"]`) : null;
  if (!again) {
    host.querySelector<HTMLTextAreaElement>("textarea[name=prompt]")?.focus();
    return;
  }
  again.focus();
  if (caret && (again instanceof HTMLInputElement || again instanceof HTMLTextAreaElement)) again.setSelectionRange(caret[0], caret[1]);
}

function paint(): void {
  capture();
  repaint();
}

async function loadDirs(machine: string): Promise<void> {
  if (!current) return;
  const me = current;
  try {
    const dirs = await invoke<string[]>("list_project_dirs", { machine });
    if (current !== me || me.model.machine !== machine) return;
    if (me.preset?.path) {
      const folder = folderFor(me.preset.path, dirs);
      if (folder) {
        // Read the screen first, so the repaint below cannot take the old (empty) folder back.
        capture();
        me.model.dirs = dirs;
        me.model.dir = folder;
        me.model.needsSetup = false;
        repaint();
        return;
      }
    }
    me.model.dirs = dirs;
    // An assistant with no folders has no projects directory set over there.
    me.model.needsSetup = machine !== "" && dirs.length === 0;
  } catch (e) {
    if (current !== me || me.model.machine !== machine) return;
    const msg = String(e);
    if (machine === "" && msg.includes("projects directory")) me.model.needsSetup = true;
    else me.model.status = { ok: false, text: msg };
  }
  paint();
}

/**
 * Asks the machine which agents it can start. The modal is usable before the
 * answer (locally the first one waits seconds for the agents' model lists),
 * and a failure leaves it offering Claude Code alone.
 */
async function loadAgents(machine: string, pick?: { agent: Harness; custom: string }): Promise<void> {
  const me = current;
  if (!me) return;
  type Reply = { agents: AgentInfo[]; names: boolean; worktrees?: boolean; terminals?: TerminalChoices; custom?: CustomAgent[] };
  let reply: Reply;
  try {
    reply = await invoke<Reply>("list_agents", { machine });
  } catch {
    reply = { agents: [CLAUDE_AGENT], names: machine === "", worktrees: machine === "" };
  }
  if (current !== me || me.model.machine !== machine) return;
  capture();
  me.model.agents = reply.agents.length > 0 ? reply.agents : [CLAUDE_AGENT];
  me.model.names = reply.names;
  me.model.worktrees = reply.worktrees ?? false;
  me.model.terminals = reply.terminals ?? null;
  // A pick this machine has stays; one it lacks gives way to its default.
  const picked = me.model.terminal;
  me.model.terminal = reply.terminals ? (picked && reply.terminals.choices.includes(picked) ? picked : reply.terminals.default) : null;
  // Custom agents only as the machine's own listing names them: an older Maya sends none.
  me.model.customAgents = reply.custom ?? [];
  // Only this machine makes one, and only once its Maya says it knows them.
  me.model.allowNew = machine === "" && hasLocalMachine() && reply.custom !== undefined;
  const listed = (p: { custom?: string } | null | undefined) => !!p?.custom && me.model.customAgents!.some((c) => c.id === p.custom);
  // A custom brain is this machine's own: another machine's ids name its own agents.
  const brain = pick ? null : await brainChoice();
  const custom = pick && listed(pick) ? pick : machine === "" && brain && listed(brain) ? brain : null;
  const wanted = custom ? custom.agent : defaultAgent(me.model.agents, brain?.agent ?? "claude-code");
  if (current !== me || me.model.machine !== machine) return;
  me.model.agent = wanted;
  me.model.custom = custom?.custom;
  me.model.options = optionsFor(wanted);
  me.model.agentsLoaded = true;
  repaint();
}

/**
 * "Custom…": the form opens over this one and is always seen through. A
 * saved agent is picked once the machine lists it again; a cancel leaves the
 * pick as it was.
 */
async function addCustomAgent(): Promise<void> {
  const me = current;
  if (!me) return;
  capture();
  const saved = await openCustomAgentForm();
  if (!saved || current !== me) return;
  await loadAgents(me.model.machine, { agent: saved.agent.kind, custom: saved.agent.id });
}

async function chooseMachine(machine: string): Promise<void> {
  if (!current) return;
  // Keep what was on screen before the fields change under it.
  capture();
  const m = current.model;
  m.machine = machine;
  m.dir = null;
  // A path names a folder on the machine it was typed for; it stays in the box for coming back.
  m.otherDir = false;
  m.dirs = [];
  // Setup belongs to the machine that needed it; `loadDirs` decides again for this one.
  m.needsSetup = false;
  // Claude Code only until the machine says what else it has; `loadAgents` brings back the last agent.
  m.agents = [CLAUDE_AGENT];
  m.agent = "claude-code";
  m.custom = undefined;
  m.customAgents = [];
  m.allowNew = false;
  m.names = machine === "";
  m.worktrees = machine === "";
  m.agentsLoaded = false;
  // The pick belongs to the machine that offered it; `loadAgents` brings this one's.
  m.terminals = null;
  m.terminal = null;
  m.options = optionsFor("claude-code");
  repaint();
  void loadAgents(machine);
  await loadDirs(machine);
}

async function start(machine: string, dir: string | null, prompt: string, choices: StartChoices): Promise<void> {
  if (!current || current.model.busy || pending.running("new-start")) return;
  const me = current;
  me.model.busy = true;
  me.model.dir = dir;
  me.model.prompt = prompt;
  me.model.name = choices.name;
  const { model, effort, mode } = choices;
  me.model.options = lastOptions[choices.agent] = { model, effort, mode };
  me.model.status = { ok: true, text: dir ? "Starting…" : "Choosing a repository…" };
  paint();
  try {
    const r = await pending.run("new-start", () => invoke<StartResult>("start_session", { dir, prompt, options: choices, machine }));
    if (!r) {
      if (current === me) {
        me.model.busy = false;
        me.model.status = null;
        paint();
      }
      return;
    }
    if (!me.preset) {
      draft = "";
      draftName = "";
    }
    // The prompt is spent: closing the form, which the opener below does, must not keep it as a draft.
    me.model.done = true;
    // A Native session's terminal opens at once, in place of this form.
    if (openStarted(r.nativeTerm, r.dir) || current !== me) {
      showToast(startedText(r));
      return;
    }
    // The prompt is spent: clear it everywhere and keep Start disabled until the modal closes.
    me.model.busy = true;
    me.model.prompt = "";
    me.model.name = "";
    me.model.status = { ok: true, text: startedText(r) };
    paint();
    setTimeout(() => {
      if (current === me) closeNewSession();
    }, 1500);
  } catch (e) {
    if (current !== me) {
      showToast(String(e));
      return;
    }
    me.model.busy = false;
    me.model.status = { ok: false, text: String(e) };
    paint();
  }
}

/** Types `prompt` into a running session; the form closes on success and keeps the error otherwise. */
async function send(sessionId: string, prompt: string): Promise<void> {
  if (!current || current.model.busy || pending.running("new-send")) return;
  const me = current;
  const name = me.model.sendTo?.sessions.find((c) => c.sessionId === sessionId)?.name ?? "the session";
  capture();
  me.model.busy = true;
  me.model.prompt = prompt;
  me.model.status = { ok: true, text: "Sending…" };
  repaint();
  try {
    const sent = await pending.run("new-send", () => invoke("send_reply", { sessionId, text: prompt, attachments: [] }).then(() => true));
    if (!sent) {
      if (current === me) {
        me.model.busy = false;
        me.model.status = null;
        repaint();
      }
      return;
    }
    me.model.done = true;
    if (current === me) closeNewSession();
    showToast(`Sent to ${name}`);
  } catch (e) {
    if (current !== me) {
      showToast(String(e));
      return;
    }
    capture();
    me.model.busy = false;
    me.model.status = { ok: false, text: String(e) };
    repaint();
  }
}

/** Waits for Maya's check, then picks its session unless the user has chosen meanwhile. */
async function awaitCheck(check: Promise<{ session: string; why: string } | null>): Promise<void> {
  const me = current;
  if (!me) return;
  const answer = await check.catch(() => null);
  if (current !== me) return;
  capture();
  const m = me.model;
  m.checking = false;
  const card = m.sendTo && answer ? preselectable(m.sendTo, answer.session) : null;
  if (card && answer && !m.sendTouched) {
    m.sendTarget = card.sessionId;
    m.checkWhy = answer.why;
  }
  repaint();
}

/** Opens the + form; with a `preset`, filled in from a My Work item. */
export async function openNewSession(preset?: NewSessionPreset): Promise<void> {
  closeNewSession();
  const keyHandler = (e: KeyboardEvent) => {
    if (e.key === "Escape") closeNewSession();
  };
  current = {
    model: {
      dirs: [],
      dir: null,
      typedDir,
      prompt: preset ? preset.prompt : draft,
      options: optionsFor("claude-code"),
      status: null,
      busy: false,
      needsSetup: false,
      machines: initialChoices(),
      machine: "",
      // Claude Code until this Mac's listing arrives; `loadAgents` brings back the last agent.
      agents: [CLAUDE_AGENT],
      agent: "claude-code",
      names: true,
      worktrees: true,
      worktree: false,
      agentsLoaded: false,
      findingMachine: hasLocalMachine() && !!preset?.machine,
      name: preset ? "" : draftName,
      terminals: null,
      terminal: null,
      sendTo: preset?.sendTo,
      sendTarget: preset?.sendTo ? (preselectable(preset.sendTo, preset.sendTo.picked)?.sessionId ?? null) : null,
      checking: !!preset?.sendTo?.check,
      checkWhy: "",
      sendTouched: false,
    },
    keyHandler,
    preset: preset ?? null,
  };
  document.addEventListener("keydown", keyHandler);
  paint();
  if (preset?.sendTo?.check) void awaitCheck(preset.sendTo.check);
  const listing = invoke<MachineInfo[]>("list_machines").catch(() => [] as MachineInfo[]);
  if (hasLocalMachine()) {
    const me = current;
    const listed = listing.then((machines) => {
      if (current !== me) return;
      me.model.machines = machineChoices(machines);
      me.model.findingMachine = false;
      paint();
      // The item's own machine, when it is connected.
      const picked = presetMachine(me.preset?.machine ?? null, me.model.machines);
      if (picked && picked !== me.model.machine) return chooseMachine(picked);
    });
    void loadAgents("");
    await loadDirs("");
    await listed;
    return;
  }
  // No sessions here: the first connected assistant is the machine, or there is nothing to start.
  const machines = machineChoices(await listing);
  if (!current) return;
  current.model.machines = machines;
  if (machines.length === 0) {
    current.model.noMachines = true;
    paint();
    return;
  }
  await chooseMachine(presetMachine(current.preset?.machine ?? null, machines) ?? machines[0].value);
}

export function closeNewSession(): void {
  if (!current) return;
  const host = document.getElementById("modal-host");
  const ta = host?.querySelector<HTMLTextAreaElement>("textarea[name=prompt]");
  const name = host?.querySelector<HTMLInputElement>("input[name=name]");
  // Keep the drafts even mid-start; only a successful start spends them.
  // A form opened from an item is not the + form: it leaves the draft alone.
  if (ta && !current.model.done && !current.preset) draft = ta.value;
  if (name && !current.model.done && !current.preset) draftName = name.value;
  const path = host?.querySelector<HTMLInputElement>("input[name=dirPath]");
  if (path) typedDir = path.value;
  if (host) saveOptions(host, current.model.agent);
  document.removeEventListener("keydown", current.keyHandler);
  current = null;
  document.getElementById("modal-host")?.replaceChildren();
}
