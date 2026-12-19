import attach from "./assets/icons/attach.svg?raw";
import branch from "./assets/icons/branch.svg?raw";
import checkCircle from "./assets/icons/check-circle.svg?raw";
import clock from "./assets/icons/clock.svg?raw";
import comment from "./assets/icons/comment.svg?raw";
import github from "./assets/icons/github.svg?raw";
import gitlab from "./assets/icons/gitlab.svg?raw";
import close from "./assets/icons/close.svg?raw";
import compact from "./assets/icons/compact.svg?raw";
import edit from "./assets/icons/edit.svg?raw";
import more from "./assets/icons/more.svg?raw";
import play from "./assets/icons/play.svg?raw";
import remote from "./assets/icons/remote.svg?raw";
import reply from "./assets/icons/reply.svg?raw";
import resume from "./assets/icons/resume.svg?raw";
import pullRequest from "./assets/icons/pull-request.svg?raw";
import refresh from "./assets/icons/refresh.svg?raw";
import search from "./assets/icons/search.svg?raw";
import spinner from "./assets/icons/spinner.svg?raw";
import stop from "./assets/icons/stop.svg?raw";
import team from "./assets/icons/team.svg?raw";
import terminal from "./assets/icons/terminal.svg?raw";
import tick from "./assets/icons/tick.svg?raw";
import xCircle from "./assets/icons/x-circle.svg?raw";

/**
 * Card icons, kept as plain SVG files in src/assets/icons so they can be
 * edited in Inkscape. Draw strokes and fills with `currentColor` so the
 * icon takes the button's text colour.
 */
const FILES = {
  terminal, reply, compact, resume, remote, close, search, stop, github, gitlab,
  // The Pull Requests rows: the heading, the behind badge and its button,
  // and one icon per reviewer state so colour is never the only difference.
  "pull-request": pullRequest, branch, refresh, "check-circle": checkCircle, "x-circle": xCircle, comment, clock, tick, team, spinner,
  // The My Work rows: Edit (a pencil), the add row's More (three dots) and Start (a play triangle).
  edit, more, play,
  // A session's message box: Attach (a paperclip).
  attach,
} as const;

export type IconName = keyof typeof FILES;

/** The icon's `<svg>` element, sized and classed for a button. */
export function iconElement(name: IconName, size = 14): SVGSVGElement {
  const tpl = document.createElement("template");
  tpl.innerHTML = FILES[name].replace(/<\?xml[^>]*\?>/, "").trim();
  const svg = tpl.content.querySelector("svg");
  if (!svg) throw new Error(`icon ${name} has no <svg> root`);
  svg.classList.add("icon", `icon-${name}`);
  svg.setAttribute("width", String(size));
  svg.setAttribute("height", String(size));
  svg.setAttribute("aria-hidden", "true");
  return svg as SVGSVGElement;
}

/** A button showing only an icon, with the label as tooltip and accessible name. */
export function iconButton(icon: IconName, label: string, className = "card__btn"): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = `${className} card__btn--icon`;
  b.title = label;
  b.setAttribute("aria-label", label);
  b.replaceChildren(iconElement(icon));
  return b;
}
