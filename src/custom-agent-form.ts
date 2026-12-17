import { invoke } from "@tauri-apps/api/core";
import { CUSTOM_KINDS } from "./agent-picker";
import { harnessLabel } from "./harness";
import { pending } from "./pending";
import { showToast } from "./toast";
import type { Harness, SavedCustomAgent } from "./types";

function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
}

/**
 * The form that adds a custom agent on this machine: the shell command and
 * the agent it behaves like. Resolves with the saved agent, or null when
 * cancelled. It opens over whatever is on screen, so it has its own layer.
 */
export function openCustomAgentForm(): Promise<SavedCustomAgent | null> {
  return new Promise((resolve) => {
    const root = el("div", "modal customagent");
    const backdrop = el("div", "modal__backdrop");
    const panel = el("section", "modal__panel modal__panel--compact");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-modal", "true");

    const head = el("header", "modal__head");
    const titles = el("div", "modal__titles");
    titles.append(el("h2", "modal__title", "Custom agent"));
    const close = el("button", "modal__close", "×");
    close.type = "button";
    close.setAttribute("aria-label", "Close");
    head.append(titles, close);

    const body = el("div", "newsession");
    const commandField = el("label", "newsession__field");
    commandField.append(el("span", "newsession__label", "Command, as you type it in your shell on this machine"));
    const command = el("input", "newsession__select");
    command.type = "text";
    command.name = "command";
    command.placeholder = "claude-max";
    command.autocomplete = "off";
    command.spellcheck = false;
    commandField.append(command);

    const kindField = el("label", "newsession__field");
    kindField.append(el("span", "newsession__label", "Behaves like"));
    const kind = el("select", "newsession__select");
    kind.name = "kind";
    for (const k of CUSTOM_KINDS) {
      const option = document.createElement("option");
      option.value = k;
      option.textContent = harnessLabel(k);
      kind.append(option);
    }
    kindField.append(kind);

    const error = el("p", "customagent__error newsession__warning");
    error.setAttribute("role", "alert");
    error.hidden = true;

    const actions = el("div", "newsession__actions");
    const cancel = el("button", "card__btn", "Cancel");
    cancel.type = "button";
    cancel.dataset.action = "cancel";
    const save = el("button", "card__btn card__btn--primary", "Save");
    save.type = "button";
    save.dataset.action = "save";
    save.dataset.pending = "custom-agent-save";
    actions.append(cancel, save);
    body.append(commandField, kindField, error, actions);
    panel.append(head, body);
    root.append(backdrop, panel);

    const opener = document.activeElement;
    // While a save is in flight the form stays open, so its result is not lost.
    let saving = false;
    const finish = (result: SavedCustomAgent | null) => {
      document.removeEventListener("keydown", onKey, true);
      root.remove();
      if (opener instanceof HTMLElement && document.contains(opener)) opener.focus();
      resolve(result);
    };
    const dismiss = () => {
      if (!saving) finish(null);
    };
    // In the capture phase, so Escape reaches this form before the New session
    // form or viewer under it, and stops there.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      dismiss();
    };
    const submit = async () => {
      const text = command.value.trim();
      if (!text) {
        error.textContent = "Type the command that starts the agent.";
        error.hidden = false;
        command.focus();
        return;
      }
      error.hidden = true;
      saving = true;
      try {
        const saved = await pending.run("custom-agent-save", () => invoke<SavedCustomAgent>("save_custom_agent", { command: text, kind: kind.value as Harness }));
        saving = false;
        if (saved) {
          if (saved.note) showToast(saved.note, 8000);
          finish(saved);
        }
      } catch (e) {
        saving = false;
        error.textContent = e instanceof Error ? e.message : String(e);
        error.hidden = false;
      }
    };

    backdrop.addEventListener("click", dismiss);
    close.addEventListener("click", dismiss);
    cancel.addEventListener("click", dismiss);
    save.addEventListener("click", () => void submit());
    command.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        void submit();
      }
    });
    document.addEventListener("keydown", onKey, true);
    document.body.append(root);
    command.focus();
  });
}
