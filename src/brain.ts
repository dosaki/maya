import { invoke } from "@tauri-apps/api/core";
import type { AgentInfo } from "./newsession";
import type { Harness } from "./types";

/** The agent that powers Maya, from the config; Claude Code when unset or unreadable. */
export async function brainAgent(): Promise<Harness> {
  return (await brainChoice()).agent;
}

/** Maya's agent with, when it is one, the id of the custom agent (of that kind) on this machine. */
export async function brainChoice(): Promise<{ agent: Harness; custom?: string }> {
  try {
    const c = await invoke<{ agent?: Harness | null; agentCustom?: string | null }>("get_config");
    const agent = c.agent ?? "claude-code";
    return c.agentCustom ? { agent, custom: c.agentCustom } : { agent };
  } catch {
    return { agent: "claude-code" };
  }
}

/** The agent a modal starts on: Maya's when the machine has it, else the first listed. */
export function defaultAgent(agents: AgentInfo[], brain: Harness): Harness {
  if (agents.some((a) => a.harness === brain)) return brain;
  return agents[0]?.harness ?? "claude-code";
}
