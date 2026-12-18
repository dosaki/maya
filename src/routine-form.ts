// The routine form: create or edit a routine on this machine. It opens over
// whatever is on screen, builds its fields once and shows or hides the part
// of the schedule that the chosen kind needs. The agent and model selects are
// filled with `fillAgentSelect` (which keeps equal option nodes).

import { agentOptions, agentValue, fillAgentSelect, parseAgentValue } from "./agent-picker";
import { fromInputValue, toInputValue } from "./due";
import type { AgentInfo } from "./newsession";
import { pending } from "./pending";
import type { CustomAgent, Harness, Routine, RoutineSchedule } from "./types";

export interface RoutineFormDeps {
  /** A Tauri command: `routine_save` and `routine_delete`. */
  invoke(cmd: string, args?: Record<string, unknown>): Promise<unknown>;
  /** The built-in agents this machine can start, from `list_agents`. */
  agents: AgentInfo[];
  custom: CustomAgent[];
  /** The machine the routine runs on: this machine's name, "" when it has none. */
  machine: string;
  /** This Maya runs the brain, so "Maya (herself)" can be picked. */
  herself: boolean;
  /** Called after a save or delete, once the form is closed. */
  onDone?(): void;
}

export const AGENT_NOTE = "This agent reaches Maya's tools only if you added them to its own settings (Settings → Maya's tools).";
export const UNATTENDED_NOTE = "Runs are unattended. Put what needs asking (payments, account changes) in the instructions; the agent decides when to stop and ask, and small local models are less reliable at that.";
export const HERSELF_NOTE = "At each run, these instructions go to Maya as a message. It runs where Maya's brain runs: the main.";
const HERSELF_VALUE = "herself";
export const INSTRUCTIONS_PLACEHOLDER = "What should the agent do? You can call a skill, e.g. /inbox-watch.";

/** Mirrors core `run::reaches_maya_by_itself`: only these two get Maya's tools without the user's own set-up. */
export function reachesMaya(agent: Harness): boolean {
  return agent === "claude-code" || agent === "codex";
}

const DAY_NAMES = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const KINDS: [RoutineSchedule["kind"], string][] = [["every", "Every"], ["at", "At"], ["once", "Once"], ["manual", "Only when asked"]];

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
}

function field(label: string, control: HTMLElement): HTMLLabelElement {
  const f = el("label", "newsession__field");
  f.append(el("span", "newsession__label", label), control);
  return f;
}

function input(type: string, name: string, className = "newsession__select"): HTMLInputElement {
  const i = el("input", className);
  i.type = type;
  i.name = name;
  return i;
}

const two = (n: number) => String(n).padStart(2, "0");
const minutesToTime = (m: number) => `${two(Math.floor(m / 60))}:${two(m % 60)}`;

/** "HH:MM" as minutes after midnight; null when empty or not a time. */
function timeToMinutes(s: string): number | null {
  const m = /^(\d{1,2}):(\d{2})/.exec(s.trim());
  if (!m) return null;
  const v = Number(m[1]) * 60 + Number(m[2]);
  return v < 1440 ? v : null;
}

/** Opens the form over `root`: to edit `routine`, or for a new routine with null. */
export function openRoutineForm(root: HTMLElement, routine: Routine | null, deps: RoutineFormDeps): void {
  const layer = el("div", "modal routineform");
  const backdrop = el("div", "modal__backdrop");
  const panel = el("section", "modal__panel modal__panel--compact");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-modal", "true");

  const head = el("header", "modal__head");
  const titles = el("div", "modal__titles");
  titles.append(el("h2", "modal__title", routine ? "Edit routine" : "New routine"));
  const close = el("button", "modal__close", "×");
  close.type = "button";
  close.setAttribute("aria-label", "Close");
  head.append(titles, close);

  const body = el("div", "newsession routineform__body");

  const name = input("text", "name");
  name.maxLength = 80;
  name.autocomplete = "off";
  name.value = routine?.name ?? "";

  const instructions = el("textarea", "newsession__select routineform__instructions");
  instructions.name = "instructions";
  instructions.rows = 6;
  instructions.placeholder = INSTRUCTIONS_PLACEHOLDER;
  instructions.value = routine?.instructions ?? "";

  const agentSelect = el("select", "newsession__select");
  agentSelect.name = "agent";
  const options = agentOptions(deps.agents, deps.custom, false);
  // Kept when editing a herself routine, so an edit on another machine's copy does not lose it.
  if (deps.herself || routine?.herself) options.push({ value: HERSELF_VALUE, label: "Maya (herself)" });
  fillAgentSelect(agentSelect, options, routine?.herself ? HERSELF_VALUE : agentValue(routine?.agent ?? "claude-code", routine?.custom ?? undefined));
  const agentNote = el("p", "newsession__hint routineform__note", AGENT_NOTE);
  const herselfNote = el("p", "newsession__hint routineform__note", HERSELF_NOTE);
  const unattendedNote = el("p", "newsession__hint routineform__note", UNATTENDED_NOTE);

  const modelSelect = el("select", "newsession__select");
  modelSelect.name = "model";
  const isHerself = () => agentSelect.options[agentSelect.selectedIndex]?.value === HERSELF_VALUE;
  const pick = () => parseAgentValue(agentSelect.options[agentSelect.selectedIndex]?.value ?? "", deps.custom);
  const pickedAgent = (): { agent: Harness; custom?: string } => {
    if (isHerself()) return { agent: "other" };
    const p = pick();
    return p === "new" ? { agent: "claude-code" } : p;
  };
  const fillModels = (selected: string) => {
    const info = deps.agents.find((a) => a.harness === pickedAgent().agent);
    const choices = [{ value: "", label: "Default" }, ...(info?.models ?? []).map((m) => ({ value: m.id, label: m.label }))];
    // A model the list no longer has stays pickable, so an edit does not reset it.
    if (selected && !choices.some((c) => c.value === selected)) choices.push({ value: selected, label: selected });
    fillAgentSelect(modelSelect, choices, selected);
  };
  const modelField = field("Model", modelSelect);

  const folder = input("text", "folder");
  const folderField = field("Folder", folder);
  folder.autocomplete = "off";
  folder.spellcheck = false;
  folder.placeholder = "Maya's own folder for this routine";
  folder.value = routine?.folder ?? "";

  // The schedule.
  const sched = routine?.schedule ?? { kind: "every" as const, minutes: 60, days: 0 };
  const kind = el("select", "newsession__select");
  kind.name = "schedule";
  for (const [v, label] of KINDS) {
    const o = document.createElement("option");
    o.value = v;
    o.textContent = label;
    kind.append(o);
  }
  kind.value = sched.kind;

  // Every.
  const everySection = el("div", "routineform__section");
  const everyN = input("number", "every-n", "newsession__select routineform__num");
  everyN.min = "1";
  const everyUnit = el("select", "newsession__select");
  everyUnit.name = "every-unit";
  for (const [v, label] of [["min", "min"], ["h", "h"]]) {
    const o = document.createElement("option");
    o.value = v;
    o.textContent = label;
    everyUnit.append(o);
  }
  const windowOn = input("checkbox", "window-on", "");
  const windowFrom = input("time", "window-from");
  const windowTo = input("time", "window-to");
  windowFrom.value = "09:00";
  windowTo.value = "17:00";
  const syncWindow = () => {
    windowFrom.disabled = !windowOn.checked;
    windowTo.disabled = !windowOn.checked;
  };
  windowOn.addEventListener("change", syncWindow);
  const everyRow = el("div", "routineform__row");
  everyRow.append(el("span", "newsession__label", "Every"), everyN, everyUnit);
  const windowRow = el("div", "routineform__row");
  const windowLabel = el("label", "newsession__check");
  windowLabel.append(windowOn, "Only between");
  windowRow.append(windowLabel, windowFrom, el("span", "newsession__label", "and"), windowTo);
  everySection.append(everyRow, windowRow);

  // At.
  const atSection = el("div", "routineform__section");
  const atTimes = el("div", "routineform__times");
  const addTime = (minutes: number | null) => {
    const row = el("div", "routineform__row routineform__time");
    const t = input("time", "at-time");
    if (minutes !== null) t.value = minutesToTime(minutes);
    const remove = el("button", "card__btn", "Remove");
    remove.type = "button";
    remove.dataset.action = "remove-time";
    remove.addEventListener("click", () => {
      row.remove();
    });
    row.append(t, remove);
    atTimes.append(row);
  };
  const addBtn = el("button", "card__btn", "Add a time");
  addBtn.type = "button";
  addBtn.dataset.action = "add-time";
  addBtn.addEventListener("click", () => addTime(null));
  atSection.append(atTimes, addBtn);

  // Once.
  const onceSection = el("div", "routineform__section");
  const onceAt = input("datetime-local", "once-at");
  onceSection.append(field("On", onceAt));

  // Days.
  const daysSection = el("div", "routineform__section");
  const dayRow = el("div", "routineform__days");
  const dayButtons = DAY_NAMES.map((n, i) => {
    const b = el("button", "card__btn routineform__day", n);
    b.type = "button";
    b.dataset.day = String(i);
    b.setAttribute("aria-pressed", "false");
    b.addEventListener("click", () => {
      b.setAttribute("aria-pressed", b.getAttribute("aria-pressed") === "true" ? "false" : "true");
      syncDays();
    });
    dayRow.append(b);
    return b;
  });
  const daysHint = el("span", "newsession__hint", "every day");
  const syncDays = () => {
    daysHint.hidden = dayButtons.some((b) => b.getAttribute("aria-pressed") === "true");
  };
  const setDays = (mask: number) => {
    dayButtons.forEach((b, i) => b.setAttribute("aria-pressed", (mask >> i) & 1 ? "true" : "false"));
    syncDays();
  };
  const daysMask = () => dayButtons.reduce((m, b, i) => (b.getAttribute("aria-pressed") === "true" ? m | (1 << i) : m), 0);
  daysSection.append(el("span", "newsession__label", "Days"), dayRow, daysHint);

  const syncKind = () => {
    everySection.hidden = kind.value !== "every";
    atSection.hidden = kind.value !== "at";
    onceSection.hidden = kind.value !== "once";
    daysSection.hidden = kind.value !== "every" && kind.value !== "at";
  };
  kind.addEventListener("change", syncKind);

  // Fill from the routine.
  everyN.value = "60";
  setDays(0);
  addTime(null);
  if (sched.kind === "every") {
    const hours = sched.minutes >= 60 && sched.minutes % 60 === 0;
    everyN.value = String(hours ? sched.minutes / 60 : sched.minutes);
    everyUnit.value = hours ? "h" : "min";
    if (sched.window) {
      windowOn.checked = true;
      windowFrom.value = minutesToTime(sched.window.from);
      windowTo.value = minutesToTime(sched.window.to);
    }
    setDays(sched.days);
  } else if (sched.kind === "at") {
    atTimes.replaceChildren();
    for (const t of sched.times) addTime(t);
    if (sched.times.length === 0) addTime(null);
    setDays(sched.days);
  } else if (sched.kind === "once") {
    onceAt.value = toInputValue(sched.at);
  }
  syncWindow();
  syncKind();

  const limit = input("number", "limit");
  limit.min = "1";
  limit.max = "720";
  limit.value = String(routine?.limitMin ?? 30);
  const limitField = field("Time limit (minutes)", limit);

  const showNote = () => {
    const herself = isHerself();
    agentNote.hidden = herself || reachesMaya(pickedAgent().agent);
    herselfNote.hidden = !herself;
    unattendedNote.hidden = herself;
    modelField.hidden = herself;
    folderField.hidden = herself;
    limitField.hidden = herself;
  };
  fillModels(routine?.model ?? "");
  showNote();
  agentSelect.addEventListener("change", () => {
    fillModels("");
    showNote();
  });

  const enabledLabel = el("label", "newsession__check");
  const enabled = input("checkbox", "enabled", "");
  enabled.checked = routine?.enabled ?? true;
  enabledLabel.append(enabled, "On");

  const error = el("p", "routineform__error newsession__warning");
  error.setAttribute("role", "alert");
  error.hidden = true;

  const actions = el("div", "newsession__actions routineform__actions");
  let remove: HTMLButtonElement | null = null;
  if (routine) {
    remove = el("button", "card__btn", "Delete");
    remove.type = "button";
    remove.dataset.action = "delete";
    remove.dataset.pending = "routine-delete";
  }
  const cancel = el("button", "card__btn", "Cancel");
  cancel.type = "button";
  cancel.dataset.action = "cancel";
  const save = el("button", "card__btn card__btn--primary", "Save");
  save.type = "button";
  save.dataset.action = "save";
  save.dataset.pending = "routine-save";
  if (remove) actions.append(remove);
  actions.append(cancel, save);

  body.append(
    field("Name", name),
    field("Instructions", instructions),
    el("p", "newsession__hint routineform__machine", deps.machine ? `Runs on ${deps.machine}` : "Runs on this machine"),
    field("Agent", agentSelect),
    agentNote,
    herselfNote,
    modelField,
    unattendedNote,
    folderField,
    field("Schedule", kind),
    everySection,
    atSection,
    onceSection,
    daysSection,
    limitField,
    enabledLabel,
    error,
    actions,
  );
  panel.append(head, body);
  layer.append(backdrop, panel);

  const opener = document.activeElement;
  let busy = false;
  const finish = () => {
    document.removeEventListener("keydown", onKey, true);
    layer.remove();
    if (opener instanceof HTMLElement && document.contains(opener)) opener.focus();
  };
  const dismiss = () => {
    if (!busy) finish();
  };
  // In the capture phase, so Escape closes this form before anything under it.
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopImmediatePropagation();
    dismiss();
  };
  const fail = (text: string) => {
    error.textContent = text;
    error.hidden = false;
  };

  /** The schedule the fields describe, or the text of what is wrong. */
  const readSchedule = (): RoutineSchedule | string => {
    switch (kind.value) {
      case "every": {
        const n = Number(everyN.value);
        if (!Number.isInteger(n) || n < 1) return "Type how often it runs, as a whole number.";
        const minutes = everyUnit.value === "h" ? n * 60 : n;
        let window: { from: number; to: number } | undefined;
        if (windowOn.checked) {
          const from = timeToMinutes(windowFrom.value);
          const to = timeToMinutes(windowTo.value);
          if (from === null || to === null) return "Pick both times of the window.";
          window = { from, to };
        }
        return window ? { kind: "every", minutes, window, days: daysMask() } : { kind: "every", minutes, days: daysMask() };
      }
      case "at": {
        const times: number[] = [];
        for (const t of atTimes.querySelectorAll<HTMLInputElement>("input[name=at-time]")) {
          const m = timeToMinutes(t.value);
          if (m === null) return "Pick a time for each row, or remove it.";
          if (!times.includes(m)) times.push(m);
        }
        return { kind: "at", times, days: daysMask() };
      }
      case "once": {
        const at = fromInputValue(onceAt.value);
        return at === null ? "Pick the date and time." : { kind: "once", at };
      }
      default:
        return { kind: "manual" };
    }
  };

  const submit = async () => {
    const schedule = readSchedule();
    if (typeof schedule === "string") return fail(schedule);
    const agent = pickedAgent();
    const herself = isHerself();
    const next: Routine = {
      ...(routine ?? { createdAt: 0 }),
      id: routine?.id ?? "",
      name: name.value.trim(),
      instructions: instructions.value.trim(),
      agent: agent.agent,
      custom: agent.custom ?? null,
      model: herself ? null : modelSelect.value || null,
      folder: herself ? null : folder.value.trim() || null,
      schedule,
      limitMin: herself ? (routine?.limitMin ?? 30) : Number(limit.value),
      enabled: enabled.checked,
    };
    if (herself) next.herself = true;
    else delete next.herself;
    error.hidden = true;
    busy = true;
    try {
      const saved = await pending.run("routine-save", () => deps.invoke("routine_save", { routine: next }));
      if (saved === undefined) return;
      busy = false;
      finish();
      deps.onDone?.();
    } catch (e) {
      fail(e instanceof Error ? e.message : String(e));
    } finally {
      busy = false;
    }
  };

  let armed = false;
  remove?.addEventListener("click", async () => {
    if (!routine || !remove) return;
    if (!armed) {
      armed = true;
      remove.textContent = "Delete — click again";
      return;
    }
    error.hidden = true;
    busy = true;
    try {
      const done = await pending.run("routine-delete", () => deps.invoke("routine_delete", { id: routine.id }));
      if (done === undefined && pending.running("routine-delete")) return;
      busy = false;
      finish();
      deps.onDone?.();
    } catch (e) {
      armed = false;
      remove.textContent = "Delete";
      fail(e instanceof Error ? e.message : String(e));
    } finally {
      busy = false;
    }
  });

  /** What the fields hold, to tell whether anything was changed. */
  const snapshot = () =>
    JSON.stringify([
      ...[...body.querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>("input, select, textarea")].map((f) =>
        f instanceof HTMLInputElement && f.type === "checkbox" ? f.checked : f instanceof HTMLSelectElement ? (f.options[f.selectedIndex]?.value ?? "") : f.value,
      ),
      ...dayButtons.map((b) => b.getAttribute("aria-pressed")),
    ]);
  const unchanged = snapshot();
  // A stray click beside the form must not throw away what was typed;
  // Escape, Cancel and × still close it.
  backdrop.addEventListener("click", () => {
    if (snapshot() === unchanged) dismiss();
  });
  close.addEventListener("click", dismiss);
  cancel.addEventListener("click", dismiss);
  save.addEventListener("click", () => void submit());
  document.addEventListener("keydown", onKey, true);
  root.append(layer);
  name.focus();
}
