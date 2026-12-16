import { describe, expect, it } from "vitest";
import { CLAUDE_AGENT, type AgentInfo } from "./newsession";
import { NEW_CUSTOM, agentOptions, agentValue, customLabel, fillAgentSelect, parseAgentValue } from "./agent-picker";
import type { CustomAgent } from "./types";

const codex: AgentInfo = { harness: "codex", models: [], efforts: [], modes: [] };
const max: CustomAgent = { id: "agent-3", command: "claude-max", kind: "claude-code" };

describe("agent picker", () => {
  it("lists built-ins, then custom agents, then Custom…", () => {
    expect(agentOptions([CLAUDE_AGENT, codex], [max], true)).toEqual([
      { value: "claude-code", label: "Claude Code" },
      { value: "codex", label: "Codex" },
      { value: "custom:agent-3", label: "claude-max · Claude Code" },
      { value: NEW_CUSTOM, label: "Custom…" },
    ]);
  });

  it("leaves Custom… out when new agents are not allowed", () => {
    expect(agentOptions([CLAUDE_AGENT], [max], false).map((o) => o.value)).toEqual(["claude-code", "custom:agent-3"]);
  });

  it("round-trips a custom value to its kind", () => {
    expect(agentValue("claude-code")).toBe("claude-code");
    expect(agentValue("claude-code", "agent-3")).toBe("custom:agent-3");
    expect(customLabel(max)).toBe("claude-max · Claude Code");
    expect(parseAgentValue("custom:agent-3", [max])).toEqual({ agent: "claude-code", custom: "agent-3" });
    expect(parseAgentValue(NEW_CUSTOM, [max])).toBe("new");
    expect(parseAgentValue("codex", [max])).toEqual({ agent: "codex" });
  });

  it("a value for an unknown custom id parses as the built-in default", () => {
    expect(parseAgentValue("custom:gone", [max])).toEqual({ agent: "claude-code" });
  });

  it("fillAgentSelect keeps the same option nodes when nothing changed", () => {
    const select = document.createElement("select");
    const options = agentOptions([CLAUDE_AGENT, codex], [max], true);
    fillAgentSelect(select, options, "codex");
    const before = [...select.options];
    fillAgentSelect(select, options, "codex");
    expect([...select.options]).toEqual(before);
    expect(select.options.length).toBe(4);
    expect(select.options[select.selectedIndex].value).toBe("codex");
    fillAgentSelect(select, options.slice(0, 2), "custom:agent-3");
    expect(select.options.length).toBe(2);
    expect(select.options[select.selectedIndex].value).toBe("claude-code");
  });
});
