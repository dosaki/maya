import { harnessLabel } from "./harness";
import { keepEqualChildren } from "./morph";
import type { AgentInfo } from "./newsession";
import type { CustomAgent, Harness } from "./types";

/** The picker's value for the "Custom…" choice, which opens the form instead of picking an agent. */
export const NEW_CUSTOM = "new-custom";

/** The agents a custom command can stand for. Never OpenCode or an unknown one. */
export const CUSTOM_KINDS: Harness[] = ["claude-code", "codex", "grok", "kiro", "antigravity"];

const CUSTOM_PREFIX = "custom:";

/** The picker value for a built-in agent, or for custom agent `custom` of that kind. */
export function agentValue(agent: Harness, custom?: string): string {
  return custom ? `${CUSTOM_PREFIX}${custom}` : agent;
}

/** What a picker value stands for; a custom id this machine no longer has falls back to Claude Code. */
export function parseAgentValue(v: string, custom: CustomAgent[]): { agent: Harness; custom?: string } | "new" {
  if (v === NEW_CUSTOM) return "new";
  if (v.startsWith(CUSTOM_PREFIX)) {
    const id = v.slice(CUSTOM_PREFIX.length);
    const found = custom.find((c) => c.id === id);
    return found ? { agent: found.kind, custom: found.id } : { agent: "claude-code" };
  }
  return { agent: v as Harness };
}

export function customLabel(c: CustomAgent): string {
  return `${c.command} · ${harnessLabel(c.kind)}`;
}

export function agentOptions(builtins: AgentInfo[], custom: CustomAgent[], allowNew: boolean): { value: string; label: string }[] {
  const out = builtins.map((a) => ({ value: agentValue(a.harness), label: harnessLabel(a.harness) }));
  for (const c of custom) out.push({ value: agentValue(c.kind, c.id), label: customLabel(c) });
  if (allowNew) out.push({ value: NEW_CUSTOM, label: "Custom…" });
  return out;
}

/** Fills `select` with `options` and picks `selected` (the first when it is not there), keeping the option nodes of an unchanged list. */
export function fillAgentSelect(select: HTMLSelectElement, options: { value: string; label: string }[], selected: string): void {
  const fresh = document.createElement("select");
  for (const o of options) {
    const option = document.createElement("option");
    option.value = o.value;
    option.textContent = o.label;
    fresh.append(option);
  }
  keepEqualChildren(select, fresh);
  const at = options.findIndex((o) => o.value === selected);
  select.selectedIndex = at >= 0 ? at : 0;
}
