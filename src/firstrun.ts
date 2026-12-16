import { invoke } from "@tauri-apps/api/core";
import { HARNESS_ICON, harnessLabel } from "./harness";
import { CLAUDE_AGENT, type AgentInfo } from "./newsession";
import { NEW_CUSTOM, agentValue, customLabel } from "./agent-picker";
import { openCustomAgentForm } from "./custom-agent-form";
import type { CustomAgent, Harness } from "./types";

export interface FirstRunModel {
  /** The installed agents; null while they are being listed. */
  agents: AgentInfo[] | null;
  chosen: Harness;
  /** The chosen custom agent's id; absent for a built-in one. */
  custom?: string;
  /** This machine's custom agents, each offered after the built-in ones. */
  customAgents?: CustomAgent[];
  saving: boolean;
  error: string | null;
}

export interface FirstRunHandlers {
  onChoose(agent: Harness, custom?: string): void;
  /** "Custom…": opens the form; a saved agent becomes the choice. */
  onCustom?(): void;
  onContinue(): void;
  /** Closes without saving, after a refused save; Maya asks again next start. */
  onSkip(): void;
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const n = document.createElement(tag);
  n.className = className;
  if (text !== undefined) n.textContent = text;
  return n;
}

/** True when no agent has been chosen yet: a fresh install, or the first start after 0.10. */
export function needsFirstRun(config: { agent?: Harness | null }): boolean {
  return config.agent == null;
}

/**
 * The first-start question. It has no close button: Continue is the way out,
 * and Skip for now once a save is refused, so a config `set_config` will not
 * take (a missing projects folder, say) cannot trap the user.
 */
export function renderFirstRun(m: FirstRunModel, h: FirstRunHandlers): HTMLElement {
  const root = el("div", "modal");
  root.append(el("div", "modal__backdrop"));
  const panel = el("section", "modal__panel modal__panel--compact firstrun");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-modal", "true");
  const head = el("header", "modal__head");
  const titles = el("div", "modal__titles");
  titles.append(el("h2", "modal__title", "Which agent should power Maya?"));
  head.append(titles);
  panel.append(head);
  const body = el("div", "modal__setup");
  const chosenCustom = m.custom ? (m.customAgents ?? []).find((c) => c.id === m.custom) : undefined;
  // With no agent installed, Continue saves Claude Code unless a custom agent is picked.
  const goLabel = (custom: boolean) => (m.agents?.length === 0 && !custom ? "Continue with Claude Code" : "Continue");
  let go: HTMLButtonElement | undefined;
  if (m.agents === null) {
    body.append(el("p", "", "Looking for agents on this machine…"));
  } else {
    if (m.agents.length === 0) {
      body.append(el("p", "", "None of the agents Maya can use is installed: Claude Code, Codex, Antigravity, Grok Build, Kiro CLI or OpenCode. Install one, then pick it in Settings."));
    } else {
      body.append(el("p", "", "It interprets your voice commands, picks folders for 'Let Maya choose', and is the default for new and resumed sessions and reviews. You can change it in Settings."));
    }
    // A command of your own (Custom…) is offered even when no agent is found by name.
    const list = el("div", "resume__list");
    const radioRow = (value: string, checked: boolean, label: string, icon: string | undefined, onClick: () => void) => {
      const row = el("label", "firstrun__row");
      const radio = document.createElement("input");
      radio.type = "radio";
      radio.name = "agent";
      radio.value = value;
      radio.checked = checked;
      radio.addEventListener("click", onClick);
      row.append(radio);
      if (icon) {
        const img = document.createElement("img");
        img.src = icon;
        img.alt = "";
        img.width = 20;
        img.height = 20;
        row.append(img);
      }
      row.append(el("span", "", label));
      list.append(row);
    };
    for (const a of m.agents) radioRow(a.harness, !chosenCustom && a.harness === m.chosen, harnessLabel(a.harness), HARNESS_ICON[a.harness], () => h.onChoose(a.harness));
    for (const c of m.customAgents ?? [])
      radioRow(agentValue(c.kind, c.id), c === chosenCustom, customLabel(c), HARNESS_ICON[c.kind], () => {
        h.onChoose(c.kind, c.id);
        if (go) go.textContent = goLabel(true);
      });
    radioRow(NEW_CUSTOM, false, "Custom…", undefined, () => h.onCustom?.());
    body.append(list);
  }
  if (m.agents !== null) {
    go = el("button", "card__btn card__btn--primary", goLabel(Boolean(chosenCustom)));
    go.type = "button";
    go.dataset.action = "continue";
    go.disabled = m.saving;
    go.addEventListener("click", () => h.onContinue());
    body.append(go);
  }
  if (m.error) {
    const skip = el("button", "card__btn", "Skip for now");
    skip.type = "button";
    skip.dataset.action = "skip";
    skip.disabled = m.saving;
    skip.addEventListener("click", () => h.onSkip());
    body.append(skip);
  }
  panel.append(body);
  if (m.error) panel.append(el("div", "modal__status modal__status--error", m.error));
  root.append(panel);
  return root;
}

interface ConfigLike {
  agent?: Harness | null;
  agentModel?: string;
  [key: string]: unknown;
}

/** On a start with no agent chosen, asks which one, saves it, and closes. */
export async function maybeShowFirstRun(): Promise<void> {
  let config: ConfigLike;
  try {
    config = await invoke<ConfigLike>("get_config");
  } catch {
    return;
  }
  if (!needsFirstRun(config)) return;
  const host = document.getElementById("modal-host");
  if (!host) return;
  const model: FirstRunModel = { agents: null, chosen: "claude-code", saving: false, error: null };
  await new Promise<void>((resolve) => {
    const paint = () => host.replaceChildren(renderFirstRun(model, handlers));
    const handlers: FirstRunHandlers = {
      onChoose: (agent, custom) => {
        model.chosen = agent;
        model.custom = custom;
      },
      onCustom: () => {
        void (async () => {
          // Awaited to the end: the form owns Escape until it closes. A cancel puts the earlier choice back.
          const saved = await openCustomAgentForm();
          if (saved) {
            model.customAgents = [...(model.customAgents ?? []).filter((c) => c.id !== saved.agent.id), saved.agent];
            model.chosen = saved.agent.kind;
            model.custom = saved.agent.id;
          }
          paint();
        })();
      },
      onContinue: () => {
        void (async () => {
          model.saving = true;
          model.error = null;
          paint();
          try {
            const fresh = await invoke<ConfigLike>("get_config");
            const agentModel = model.chosen === "claude-code" ? (fresh.agentModel ?? "") : "";
            const config: ConfigLike = { ...fresh, agent: model.chosen, agentModel };
            if (model.custom) config.agentCustom = model.custom;
            else delete config.agentCustom;
            await invoke("set_config", { config });
            // Settings may already be showing, with the config read before this save.
            window.dispatchEvent(new CustomEvent("maya:config-changed"));
            host.replaceChildren();
            resolve();
          } catch (e) {
            model.saving = false;
            model.error = String(e);
            paint();
          }
        })();
      },
      onSkip: () => {
        host.replaceChildren();
        resolve();
      },
    };
    paint();
    void invoke<{ agents: AgentInfo[]; custom?: CustomAgent[] }>("list_agents", { machine: "" })
      .then((r) => {
        model.agents = r.agents;
        model.customAgents = r.custom ?? [];
        model.chosen = r.agents[0]?.harness ?? "claude-code";
      })
      .catch(() => {
        model.agents = [CLAUDE_AGENT];
        model.chosen = "claude-code";
      })
      .then(paint);
  });
}
