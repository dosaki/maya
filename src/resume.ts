import { invoke } from "@tauri-apps/api/core";
import { formatAge } from "./format";
import { showToast } from "./toast";
import { pending } from "./pending";
import { openStarted } from "./nativeopen";
import { hasLocalMachine, initialChoices, machineChoices, type MachineChoice, type MachineInfo } from "./machines";
import { CLAUDE_AGENT, type AgentInfo } from "./newsession";
import { agentOptions, agentValue, fillAgentSelect, parseAgentValue } from "./agent-picker";
import { brainAgent, defaultAgent } from "./brain";
import { renderTerminalPick } from "./terminalpick";
import type { CustomAgent, Harness, NewSessionTerminal, TerminalChoices } from "./types";

export interface ResumableSession {
  id: string;
  title: string;
  lastActiveMs: number;
  running: boolean;
}

export type { MachineChoice } from "./machines";

export interface ResumeModel {
  dirs: string[];
  dir: string | null;
  sessions: ResumableSession[];
  loading: boolean;
  status: { ok: boolean; text: string } | null;
  needsSetup: boolean;
  /** No assistant is connected and this machine runs no sessions: the form gives way to "Pair an assistant first." */
  noMachines?: boolean;
  /** "This Mac" first, then each connected assistant. */
  machines: MachineChoice[];
  /** The chosen machine's value; "" is this Mac. */
  machine: string;
  /** The chosen machine's agents, Claude Code first. */
  agents: AgentInfo[];
  agent: Harness;
  /** The chosen custom agent's id, when the pick is one; `agent` is then its kind. */
  custom?: string;
  /** The machine's custom agents; empty unless it can resume with them. */
  customAgents: CustomAgent[];
  /** Set once `loadAgents` has settled the real agent; a remembered directory waits for it before fetching sessions. */
  agentReady: boolean;
  /** Where the machine can open a session; null when its Maya is too old to say, and then no pick is offered. */
  terminals: TerminalChoices | null;
  /** The pick; null until the machine's default is known. */
  terminal: NewSessionTerminal | null;
  /** The session the dialog was opened for (My Work's Open session): its row is marked. */
  focus?: string;
}

export interface ResumeHandlers {
  onDir(dir: string): void;
  onResume(dir: string, sessionId: string): void;
  onClose(): void;
  onOpenSettings(): void;
  onMachine(machine: string): void;
  onAgent(agent: Harness, custom?: string): void;
}

const DIR_KEY = "maya.resume.dir";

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

/** Step one: pick a directory. Step two: pick one of its sessions. */
export function renderResume(m: ResumeModel, h: ResumeHandlers, nowMs: number = Date.now()): HTMLElement {
  const root = el("div", "modal");
  const backdrop = el("div", "modal__backdrop");
  backdrop.addEventListener("click", () => h.onClose());
  const panel = el("section", "modal__panel modal__panel--compact");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-modal", "true");

  const head = el("header", "modal__head");
  const titles = el("div", "modal__titles");
  titles.append(el("h2", "modal__title", "Resume session"));
  const close = el("button", "modal__close", "×");
  close.type = "button";
  close.dataset.action = "close";
  close.setAttribute("aria-label", "Close");
  close.addEventListener("click", () => h.onClose());
  head.append(titles, close);
  panel.append(head);

  const form = el("div", "newsession");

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

  const customAgents = m.customAgents ?? [];
  const options = agentOptions(m.agents, customAgents, false);
  if (options.length > 1) {
    const agentLabel = el("label", "newsession__field");
    agentLabel.append(el("span", "newsession__label", "Agent"));
    const agentSelect = el("select", "newsession__select");
    agentSelect.name = "agent";
    const known = m.custom && customAgents.some((c) => c.id === m.custom);
    const shown = agentValue(m.agents.some((a) => a.harness === m.agent) ? m.agent : m.agents[0].harness, known ? m.custom : undefined);
    fillAgentSelect(agentSelect, options, shown);
    agentSelect.addEventListener("change", () => {
      const choice = parseAgentValue(agentSelect.options[agentSelect.selectedIndex]?.value ?? shown, customAgents);
      if (choice === "new") return;
      if (choice.custom) h.onAgent(choice.agent, choice.custom);
      else h.onAgent(choice.agent);
    });
    agentLabel.append(agentSelect);
    form.append(agentLabel);
  }

  if (m.terminals) {
    const pick = renderTerminalPick(m.terminals, m.terminal);
    const sel = pick.querySelector("select")!;
    sel.addEventListener("change", () => {
      m.terminal = sel.value as NewSessionTerminal;
    });
    form.append(pick);
  }

  if (m.noMachines) {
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

  const dirLabel = el("label", "newsession__field");
  dirLabel.append(el("span", "newsession__label", "Directory"));
  const select = el("select", "newsession__select");
  select.name = "dir";
  const none = document.createElement("option");
  none.value = "";
  none.textContent = "Choose a directory…";
  select.append(none);
  // A folder the dialog was opened at may lie outside the projects directory.
  for (const d of m.dir && !m.dirs.includes(m.dir) ? [m.dir, ...m.dirs] : m.dirs) {
    const o = document.createElement("option");
    o.value = d;
    o.textContent = d;
    select.append(o);
  }
  select.value = m.dir ?? "";
  select.addEventListener("change", () => {
    if (select.value) h.onDir(select.value);
  });
  dirLabel.append(select);
  form.append(dirLabel);

  if (!m.dir) {
    form.append(el("p", "resume__hint", "Pick a directory to see its sessions."));
  } else if (m.loading) {
    form.append(el("p", "resume__hint", "Loading sessions…"));
  } else if (m.sessions.length === 0) {
    form.append(el("p", "resume__hint", "No sessions recorded for this directory."));
  } else {
    const list = el("div", "resume__list");
    for (const s of m.sessions) {
      const row = el("button", s.id === m.focus ? "resume__row resume__row--focus" : "resume__row");
      row.type = "button";
      row.dataset.action = "resume";
      row.dataset.id = s.id;
      row.dataset.pending = `resume:${s.id}`;
      row.disabled = s.running;
      row.title = s.id;
      const top = el("div", "resume__top");
      top.append(el("span", "resume__title", s.title));
      if (s.running) top.append(el("span", "resume__chip", "running"));
      row.append(top, el("div", "resume__age", `${formatAge(s.lastActiveMs, nowMs)} ago`));
      row.addEventListener("click", () => {
        if (!row.disabled && m.dir) h.onResume(m.dir, s.id);
      });
      list.append(row);
    }
    form.append(list);
  }
  panel.append(form);
  if (m.status) panel.append(el("div", `modal__status modal__status--${m.status.ok ? "ok" : "error"}`, m.status.text));
  root.append(backdrop, panel);
  return root;
}

let current: { model: ResumeModel; keyHandler: (e: KeyboardEvent) => void } | null = null;

function rememberedDir(): string | null {
  try {
    return localStorage.getItem(DIR_KEY);
  } catch {
    return null;
  }
}

function paint(): void {
  const host = document.getElementById("modal-host");
  if (!host || !current) return;
  host.replaceChildren(
    renderResume(current.model, {
      onDir: (dir) => void loadSessions(dir),
      onResume: (dir, id) => void resume(dir, id),
      onClose: closeResume,
      onOpenSettings: () => {
        closeResume();
        document.querySelector<HTMLElement>("[data-tab=settings]")?.click();
      },
      onMachine: (machine) => void chooseMachine(machine),
      onAgent: (agent, custom) => void chooseAgent(agent, custom),
    }),
  );
  pending.apply(host);
}

async function loadDirs(machine: string): Promise<void> {
  if (!current) return;
  const me = current;
  try {
    const dirs = await invoke<string[]>("list_project_dirs", { machine });
    if (current !== me || me.model.machine !== machine) return;
    me.model.dirs = dirs;
    // An assistant with no folders has no projects directory set over there.
    me.model.needsSetup = machine !== "" && dirs.length === 0;
    const last = rememberedDir();
    if (machine === "" && last && dirs.includes(last)) {
      await loadSessions(last);
      return;
    }
  } catch (e) {
    if (current !== me || me.model.machine !== machine) return;
    const msg = String(e);
    if (machine === "" && msg.includes("projects directory")) me.model.needsSetup = true;
    else me.model.status = { ok: false, text: msg };
  }
  paint();
}

/** Lists the machine's agents and settles on `prefer` if it has it, else Maya's, then refreshes the sessions if a folder is chosen. */
async function loadAgents(machine: string, prefer?: Harness): Promise<void> {
  const me = current;
  if (!me) return;
  let agents: AgentInfo[];
  let terminals: TerminalChoices | null = null;
  let customAgents: CustomAgent[] = [];
  try {
    const reply = await invoke<{ agents: AgentInfo[]; names: boolean; terminals?: TerminalChoices; custom?: CustomAgent[]; customResume?: boolean }>("list_agents", { machine });
    terminals = reply.terminals ?? null;
    // Only a machine that says it resumes with them offers them.
    customAgents = reply.customResume === true ? (reply.custom ?? []) : [];
    // An older Maya over there resumes Claude Code only.
    agents = reply.names && reply.agents.length > 0 ? reply.agents : [CLAUDE_AGENT];
  } catch {
    agents = [CLAUDE_AGENT];
  }
  const brain = await brainAgent();
  if (current !== me || me.model.machine !== machine) return;
  me.model.agents = agents;
  me.model.agent = prefer && agents.some((a) => a.harness === prefer) ? prefer : defaultAgent(agents, brain);
  me.model.customAgents = customAgents;
  me.model.custom = undefined;
  me.model.agentReady = true;
  // A pick this machine has stays; one it lacks gives way to its default.
  const picked = me.model.terminal;
  me.model.terminals = terminals;
  me.model.terminal = terminals ? (picked && terminals.choices.includes(picked) ? picked : terminals.default) : null;
  paint();
  if (me.model.dir) await loadSessions(me.model.dir);
}

async function chooseAgent(agent: Harness, custom?: string): Promise<void> {
  if (!current) return;
  current.model.agent = agent;
  current.model.custom = custom;
  current.model.sessions = [];
  paint();
  if (current.model.dir) await loadSessions(current.model.dir);
}

async function chooseMachine(machine: string): Promise<void> {
  if (!current) return;
  current.model.machine = machine;
  current.model.dir = null;
  current.model.dirs = [];
  // Setup belongs to the machine that needed it; `loadDirs` decides again for this one.
  current.model.needsSetup = false;
  current.model.sessions = [];
  current.model.agents = [CLAUDE_AGENT];
  current.model.agent = "claude-code";
  current.model.custom = undefined;
  current.model.customAgents = [];
  current.model.agentReady = false;
  current.model.terminals = null;
  current.model.terminal = null;
  paint();
  void loadAgents(machine);
  await loadDirs(machine);
}

/**
 * Shows the folder's sessions. Until the machine's agent listing has
 * settled the agent, the folder is only shown as loading: `loadAgents`'s
 * trailing load fetches once the real agent is known, so no list is ever
 * fetched under the provisional "claude-code".
 */
async function loadSessions(dir: string): Promise<void> {
  if (!current) return;
  const me = current;
  const machine = me.model.machine;
  const agent = me.model.agent;
  const custom = me.model.custom;
  me.model.dir = dir;
  me.model.loading = true;
  me.model.status = null;
  if (machine === "") {
    try {
      localStorage.setItem(DIR_KEY, dir);
    } catch {
      /* nothing to remember */
    }
  }
  paint();
  if (!me.model.agentReady) return;
  try {
    const sessions = await invoke<ResumableSession[]>("list_resumable_sessions", { dir, machine, agent, ...(custom ? { custom } : {}) });
    // A late answer for another folder, machine or agent (the same folder name can exist on both) is dropped.
    if (current !== me || me.model.dir !== dir || me.model.machine !== machine || me.model.agent !== agent || me.model.custom !== custom) return;
    me.model.sessions = sessions;
  } catch (e) {
    if (current !== me || me.model.dir !== dir || me.model.machine !== machine || me.model.agent !== agent || me.model.custom !== custom) return;
    me.model.sessions = [];
    me.model.status = { ok: false, text: String(e) };
  }
  me.model.loading = false;
  paint();
}

async function resume(dir: string, sessionId: string): Promise<void> {
  if (!current) return;
  const me = current;
  const machine = me.model.machine;
  const agent = me.model.agent;
  const custom = me.model.custom;
  const terminal = me.model.terminals ? me.model.terminal : null;
  try {
    const out = await pending.run(`resume:${sessionId}`, () => invoke<number | null>("resume_session", { dir, sessionId, machine, agent, ...(custom ? { custom } : {}), ...(terminal ? { terminal } : {}) }).then((t) => ({ term: t })));
    if (!out) return;
    const { term } = out;
    if (current === me) closeResume();
    showToast(`Resuming in ${dir}`);
    // A session resumed in a Native terminal shows it at once.
    openStarted(term, dir);
  } catch (e) {
    if (current !== me) {
      showToast(String(e));
      return;
    }
    me.model.status = { ok: false, text: String(e) };
    paint();
  }
}

/** A fresh dialog, on this Mac until told otherwise; returns the machine listing it asked for. */
function begin(): Promise<MachineInfo[]> {
  closeResume();
  const keyHandler = (e: KeyboardEvent) => {
    if (e.key === "Escape") closeResume();
  };
  current = {
    model: {
      dirs: [],
      dir: null,
      sessions: [],
      loading: false,
      status: null,
      needsSetup: false,
      machines: initialChoices(),
      machine: "",
      agents: [CLAUDE_AGENT],
      agent: "claude-code",
      customAgents: [],
      agentReady: false,
      terminals: null,
      terminal: null,
    },
    keyHandler,
  };
  document.addEventListener("keydown", keyHandler);
  paint();
  return invoke<MachineInfo[]>("list_machines").catch(() => [] as MachineInfo[]);
}

export async function openResume(): Promise<void> {
  const listing = begin();
  if (hasLocalMachine()) {
    void listing.then((machines) => {
      if (!current) return;
      current.model.machines = machineChoices(machines);
      paint();
    });
    void loadAgents("");
    await loadDirs("");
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
  await chooseMachine(machines[0].value);
}

/**
 * The dialog opened at one session: its machine (when connected; else this
 * one), the project folder its `cwd` lies in and its agent, with its row
 * marked, one click from resuming it. My Work's Open session for a session
 * that has ended. A `cwd` outside every project folder opens the dialog
 * with no folder chosen.
 */
export async function openResumeAt(at: { machine: string | null; cwd: string; agent: Harness; session: string }): Promise<void> {
  const listing = begin();
  const me = current;
  if (!me) return;
  me.model.focus = at.session;
  const machines = machineChoices(await listing);
  if (current !== me) return;
  me.model.machines = machines;
  const machine = at.machine && machines.some((m) => m.value === at.machine) ? at.machine : (machines[0]?.value ?? "");
  me.model.machine = machine;
  // The backend names folders by their name in the projects directory, never by a path.
  const folder = await invoke<string | null>("project_folder_of", { cwd: at.cwd, machine }).catch(() => null);
  if (current !== me) return;
  me.model.dir = folder;
  me.model.loading = folder !== null;
  paint();
  void invoke<string[]>("list_project_dirs", { machine }).then(
    (dirs) => {
      if (current !== me || me.model.machine !== machine) return;
      me.model.dirs = dirs;
      paint();
    },
    () => undefined,
  );
  // Its trailing load fetches the folder's sessions under the session's agent.
  await loadAgents(machine, at.agent);
}

export function closeResume(): void {
  if (!current) return;
  document.removeEventListener("keydown", current.keyHandler);
  current = null;
  document.getElementById("modal-host")?.replaceChildren();
}
