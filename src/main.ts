import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { cardActionFor } from "./actions";
import { answerGuard, stopGuard } from "./answer";
import { boardCards, countable, renderBoard, swapBoard, wireCards } from "./board";
import { makeClickGuard, paintUnder } from "./clickguard";
import { onSessionWindowClosed, openModal, openTermViewer, refreshModal, sessionWindowOpen, setProgress } from "./modal";
import { bannerCard, endedText, localNativeCard, openStarted, setNativeOpener } from "./nativeopen";
import { CLAUDE_AGENT, closeNewSession, openNewSession, type AgentInfo } from "./newsession";
import { openRoutineForm } from "./routine-form";
import { closeResume, openResume, openResumeAt } from "./resume";
import { sessionTicks, nextEnableDelay, tickOnCard } from "./options";
import { pending, pendingName } from "./pending";
import { makeProgress } from "./progress";
import { approvalCount, deploymentActionFor, dismissRun, renderDeployments, withoutRun, type RowUi } from "./deployments";
import { makeReviewsView, OPEN_SETTINGS_GROUP, reviewActionFor, waitingCount, type ReviewUi } from "./reviews";
import { filterCards, makeSessionSearch } from "./search";
import { initRemembered } from "./remembered";
import { coveredBy, makePanes, repaintWhenUncovered } from "./panes";
import { makeTabs, type Tab } from "./tabs";
import { myWorkCount, renderMyWork, type MyWorkDeps } from "./mywork";
import { anyRunning, renderRoutines, waitingCount as routinesWaiting, type RoutinesDeps } from "./routines";
import type { OpenTarget } from "./mywork-model";
import { initSettings } from "./settings";
import { showToast } from "./toast";
import { areas, guardStart, makeWorkItemsView, startWorkItem, workItemActionFor } from "./workitems";
import { prRef, remoteTerminalToast, type Card, type CustomAgent, type DeploymentState, type GitProvider, type Pick, type ReviewState, type Routine, type RoutinesView, type WorkItemsState, type WorkView } from "./types";
import { initMute } from "./mute";
import { initVoice } from "./voice";
import { initChat } from "./chat";
import { initDebug } from "./debug";
import { maybeShowFirstRun } from "./firstrun";
import { showWhatsNew } from "./whatsnew";
import { maybeShowKeysNotice } from "./notice";
import { updates } from "./update";
import { askQuit } from "./quitguard";

let cards: Card[] = [];
const guard = makeClickGuard();
const progress = makeProgress();
setProgress(progress);
let retry: ReturnType<typeof setTimeout> | undefined;
let enableTimer: ReturnType<typeof setTimeout> | undefined;
let known = new Set<string>();
let pointer: { x: number; y: number } | null = null;
let reviews: ReviewState = { prs: [], errors: [], off: false, fetchedAt: null };
let workItems: WorkItemsState = { items: [], started: [], errors: [], sourceLabels: {}, gitOff: false, off: false, fetchedAt: null };
let deployments: DeploymentState = { runs: [], dismissed: [], error: null, off: false, assistant: false, fetchedAt: null };
const deployUi: RowUi = { busy: new Set(), errors: new Map(), showDismissed: false };
let clonesDir: string | null = null;
let tabs: ReturnType<typeof makeTabs> | null = null;
let reviewsView: ReturnType<typeof makeReviewsView> | null = null;
/** Kept out of the render so a repaint cannot forget an Update branch in flight. */
const reviewUi: ReviewUi = { busy: new Set(), errors: new Map() };
let workItemsView: ReturnType<typeof makeWorkItemsView> | null = null;
let search: ReturnType<typeof makeSessionSearch> | null = null;
let routines: RoutinesView | null = null;
let routineAgents: CustomAgent[] = [];
const routinesDeps: RoutinesDeps = {
  invoke: (cmd, args) => invoke(cmd, args),
  toast: (text) => showToast(text),
  openForm: (routine) => void openRoutineFormFor(routine),
  customAgents: () => routineAgents,
};

/** Opens the routine form with this machine's agents; a routine saved or deleted there refreshes the tab. */
async function openRoutineFormFor(routine: Routine | null): Promise<void> {
  let agents: AgentInfo[] = [CLAUDE_AGENT];
  let custom = routineAgents;
  try {
    const r = await invoke<{ agents: AgentInfo[]; custom?: CustomAgent[] }>("list_agents", { machine: "" });
    if (r.agents.length > 0) agents = r.agents;
    custom = r.custom ?? [];
    routineAgents = custom;
  } catch {
    // The form still opens, with Claude Code and the agents already known.
  }
  openRoutineForm(document.body, routine, {
    invoke: (cmd, args) => invoke(cmd, args),
    agents,
    custom,
    machine: routines?.machine ?? "",
    herself: routines?.herself ?? false,
    onDone: () => void invoke<RoutinesView>("routines_view").then(setRoutines).catch(() => {}),
  });
}

function drawRoutines(): void {
  const host = document.getElementById("routines");
  if (host && routines) renderRoutines(host, routines, Date.now(), routinesDeps);
}

function setRoutines(v: RoutinesView): void {
  routines = v;
  tabs?.setRoutineCount(routinesWaiting(v));
  panes.paint("routines");
}
let work: WorkView | null = null;
/** My Work's cards have a click guard of their own: its pane is not the board. */
const workGuard = makeClickGuard();
let workPointer: { x: number; y: number } | null = null;
let workRetry: ReturnType<typeof setTimeout> | undefined;

/**
 * Each pane is drawn only while its tab is on screen and no session window
 * covers it; the tab counts always update. A pane that missed an update is
 * drawn once when it can be seen again.
 */
const panes = makePanes<Tab>(
  () => tabs?.current() ?? null,
  {
    sessions: () => { drawBoard(); pending.apply(document.getElementById("board")); },
    mywork: () => { drawMyWork(); pending.apply(document.getElementById("mywork")); },
    routines: () => { drawRoutines(); pending.apply(document.getElementById("routines")); },
    reviews: () => { drawReviews(); pending.apply(document.getElementById("reviews")); },
    issues: () => { drawWorkItems(); pending.apply(document.getElementById("issues")); },
    deployments: () => { drawDeployments(); pending.apply(document.getElementById("deployments")); },
  },
  coveredBy(sessionWindowOpen),
);
repaintWhenUncovered(panes, onSessionWindowClosed);

function paintReviews(): void {
  tabs?.setCount(waitingCount(reviews.prs));
  panes.paint("reviews");
}

function drawReviews(): void {
  const host = document.getElementById("reviews");
  if (!host) return;
  reviewsView ??= makeReviewsView(host, reviewUi);
  reviewsView.update(reviews, Date.now(), { cards, clonesDir });
}

function paintWorkItems(): void {
  tabs?.setIssueCount(areas(workItems, cards).toPick.length);
  panes.paint("issues");
}

function drawWorkItems(): void {
  const host = document.getElementById("issues");
  if (!host) return;
  workItemsView ??= makeWorkItemsView(host);
  workItemsView.update(workItems, cards, Date.now(), startingItems);
}

const startingItems = new Set<string>();

async function startItem(key: string): Promise<void> {
  const item = workItems.items.find((i) => i.key === key);
  const host = document.getElementById("modal-host");
  if (!host) return;
  if (!item) {
    showToast("That work item is no longer on the list.");
    return;
  }
  await guardStart(startingItems, key, () => startWorkItem(item, { invoke, host, toast: showToast, opened: openStarted }), paintWorkItems);
}

async function workItemAction(target: Element): Promise<void> {
  const action = workItemActionFor(target);
  if (!action) return;
  const name = pendingName(target);
  try {
    if (action.kind === "settings") {
      document.dispatchEvent(new CustomEvent(OPEN_SETTINGS_GROUP, { detail: action.group }));
      tabs?.show("settings");
    } else if (action.kind === "session") {
      await focus(action.pid, name);
    } else if (action.kind === "open-item") {
      await pending.run(name, () => invoke("open_work_item", { key: action.key }));
    } else {
      await pending.run(name, () => startItem(action.key));
    }
  } catch (e) {
    showToast(String(e));
  }
}

function paintDeployments(): void {
  tabs?.setDeploymentCount(approvalCount(deployments.runs));
  panes.paint("deployments");
}

function drawDeployments(): void {
  const host = document.getElementById("deployments");
  if (!host) return;
  host.replaceChildren(renderDeployments(deployments, Date.now(), deployUi));
}

async function deploymentAction(target: Element): Promise<void> {
  const action = deploymentActionFor(target);
  if (!action) return;
  const name = pendingName(target);
  if (action.kind === "git-settings") {
    document.dispatchEvent(new CustomEvent(OPEN_SETTINGS_GROUP, { detail: "git" }));
    tabs?.show("settings");
  } else if (action.kind === "toggle-dismissed") {
    deployUi.showDismissed = !deployUi.showDismissed;
    paintDeployments();
  } else if (action.kind === "open-run" || action.kind === "open-blocker") {
    try {
      await pending.run(name, () => invoke("open_deployment", { repo: action.repo, runId: action.runId, blocker: action.kind === "open-blocker" }));
    } catch (e) {
      showToast(String(e));
    }
  } else if (action.kind === "dismiss" || action.kind === "undismiss") {
    // The row moves at once; the backend sends the list back too, and a failure moves it back.
    await pending.run(name, () =>
      dismissRun(action, {
        invoke,
        getState: () => deployments,
        setState: (next) => (deployments = next),
        paint: paintDeployments,
        toast: showToast,
        ui: deployUi,
      }),
    );
  } else {
    const { repo, runId, environmentIds } = action;
    if (deployUi.busy.has(runId)) return;
    deployUi.busy.add(runId);
    deployUi.errors.delete(runId);
    paintDeployments();
    try {
      const done = await pending.run(name, () => invoke(action.kind === "approve" ? "deployment_approve" : "deployment_reject", { repo, runId, environmentIds }).then(() => true));
      if (done) deployments = withoutRun(deployments, repo, runId);
    } catch (e) {
      deployUi.errors.set(runId, String(e));
      // The backend may have dropped the row already; the toast says why.
      if (!deployments.runs.some((r) => r.repo === repo && r.runId === runId)) showToast(String(e));
    }
    deployUi.busy.delete(runId);
    paintDeployments();
  }
}

/**
 * Merges the base branch into a PR's branch. The row shows it working, and
 * says so in place when the forge refuses — a merge conflict is the usual
 * reason, and it needs the person, not a toast that scrolls away.
 */
async function updateBranch(action: { forge: GitProvider; repo: string; number: number }): Promise<void> {
  const url = reviews.prs.find((p) => p.forge === action.forge && p.repo === action.repo && p.number === action.number)?.url;
  if (!url || reviewUi.busy.has(url)) return;
  reviewUi.busy.add(url);
  reviewUi.errors.delete(url);
  paintReviews();
  try {
    await invoke("update_pr_branch", { forge: action.forge, repo: action.repo, number: action.number });
  } catch (e) {
    reviewUi.errors.set(url, String(e));
  } finally {
    reviewUi.busy.delete(url);
    paintReviews();
  }
}

async function reviewAction(target: Element): Promise<void> {
  const action = reviewActionFor(target);
  if (!action) return;
  const name = pendingName(target);
  try {
    if (action.kind === "git-settings") {
      document.dispatchEvent(new CustomEvent(OPEN_SETTINGS_GROUP, { detail: "git" }));
      tabs?.show("settings");
    } else if (action.kind === "terminal") {
      await focus(action.pid, name);
    } else if (action.kind === "open-pr") {
      await pending.run(name, () => invoke("open_review_pr", { forge: action.forge, repo: action.repo, number: action.number }));
    } else if (action.kind === "update-branch") {
      await pending.run(name, () => updateBranch(action));
    } else {
      await pending.run(name, () => startReview(action));
    }
  } catch (e) {
    showToast(String(e));
  }
}

/** The Pull Requests tab's Review: Maya's agent reviews the PR in its checkout or a fresh clone. */
async function startReview(pr: { forge: GitProvider; repo: string; number: number }): Promise<void> {
  const r = await invoke<{ dir: string; nativeTerm: number | null }>("review_pr", { forge: pr.forge, repo: pr.repo, number: pr.number });
  showToast(`Reviewing ${prRef(pr)} in ${r.dir.split("/").filter(Boolean).pop() ?? r.dir}`);
  // A review in a Native terminal shows it at once: a new clone may ask to trust its folder.
  openStarted(r.nativeTerm, r.dir);
}

function paint(): void {
  paintBoard();
  // My Work after the board, and on its own: a fault there must not stop the board.
  try {
    paintMyWork();
  } catch (e) {
    console.error("My Work could not be painted", e);
  }
}

/** The search box's "3 of 12", for the tab on screen. */
function searchCount(): void {
  if (!search) return;
  if (tabs?.current() === "mywork") {
    const host = document.getElementById("mywork");
    const c = host ? myWorkCount(host) : null;
    if (c) search.setCount(c.shown, c.total);
    return;
  }
  search.setCount(countable(filterCards(boardCards(cards, debugMode), search.query())).length, countable(cards).length);
}

function paintBoard(): void {
  const counted = countable(cards);
  searchCount();
  // Option buttons rendered inside the open delay: repaint once it has elapsed.
  const delay = nextEnableDelay(cards, Date.now());
  if (enableTimer) clearTimeout(enableTimer);
  enableTimer = delay === null ? undefined : setTimeout(() => { enableTimer = undefined; paint(); }, delay + 50);
  const counts = { idle: 0, working: 0, awaiting: 0, completed: 0 };
  for (const c of counted) counts[c.state] += 1;
  tabs?.setSessionCounts(counts);
  panes.paint("sessions");
}

function drawBoard(): void {
  if (!guard.canPaint(Date.now())) {
    // The pointer is busy over the board; try again shortly rather than
    // moving cards under it.
    if (!retry) retry = setTimeout(() => { retry = undefined; panes.paint("sessions"); }, 200);
    return;
  }
  const host = document.getElementById("board");
  if (!host) return;
  const query = search?.query() ?? "";
  const shown = filterCards(boardCards(cards, debugMode), query);
  paintUnder(guard, pointer, () => swapBoard(host, renderBoard(shown, Date.now(), (c) => progress.next(c), query.trim() ? "No matches" : undefined)));
}

/** The card handling both panes of cards share; each pane brings its own click guard. */
function cardDeps(g: ReturnType<typeof makeClickGuard>, onPointer: (at: { x: number; y: number } | null) => void) {
  return {
    guard: g,
    act,
    newSession: () => {
      closeResume();
      void openNewSession();
    },
    resumeSession: () => {
      closeNewSession();
      void openResume();
    },
    pointer: onPointer,
  };
}

/** Opens a To do row's session: its card as a click on the card does, else the Resume dialog at that session. */
function openWorkSession(t: OpenTarget): void {
  if (t.kind === "card") {
    const card = cards.find((c) => c.sessionId === t.card.sessionId) ?? t.card;
    closeNewSession();
    closeResume();
    void openModal(card);
    return;
  }
  // A closed session has no window to show; Resume, opened at its folder, brings it back.
  closeNewSession();
  void openResumeAt({ machine: t.machine, cwd: t.dir, agent: t.harness, session: t.session });
}

const myWorkDeps: MyWorkDeps = {
  invoke: (cmd, args) => invoke(cmd, args),
  toast: (text) => showToast(text),
  review: (pr) => startReview(pr).catch((e) => showToast(String(e))),
  // An assistant reviews from its own forge list, which may lack the main's PR.
  canReview: (pr) => work?.role !== "assistant" || reviews.prs.some((p) => p.forge === pr.forge && p.repo === pr.repo && p.number === pr.number),
  openSession: openWorkSession,
  startFor: (preset) => {
    closeResume();
    void openNewSession(preset);
  },
  actionPrompt: () => actionPrompt,
  listDirs: () => invoke<string[]>("list_project_dirs", { machine: "" }),
  cards: cardDeps(workGuard, (at) => {
    workPointer = at;
  }),
  nextFor: (c) => progress.next(c),
  clonesDir: () => clonesDir,
  pickSession: (task, candidates) => invoke<{ session: string; why: string } | null>("pick_session", { task, candidates }),
  reviewPrompt: (pr) => invoke<string>("review_prompt", { forge: pr.forge, repo: pr.repo, number: pr.number }),
};

function paintMyWork(): void {
  panes.paint("mywork");
}

function drawMyWork(): void {
  const host = document.getElementById("mywork");
  if (!host) return;
  if (!workGuard.canPaint(Date.now())) {
    if (!workRetry) workRetry = setTimeout(() => { workRetry = undefined; panes.paint("mywork"); }, 200);
    return;
  }
  paintUnder(workGuard, workPointer, () => renderMyWork(host, work, boardCards(cards, debugMode), Date.now(), myWorkDeps, { query: search?.query() ?? "" }));
  searchCount();
}

/**
 * Opens the viewer of the local session `pid` when it runs in a terminal
 * Maya hosts: that terminal is in the viewer, not a window. False otherwise.
 */
function openNative(pid: number): boolean {
  const card = localNativeCard(cards, pid);
  if (!card) return false;
  closeNewSession();
  void openModal(card);
  return true;
}

/** Brings forward the terminal of the local session `pid`. */
async function focus(pid: number, name?: string): Promise<void> {
  if (openNative(pid)) return;
  try {
    await pending.run(name, () => invoke("focus_session", { pid }));
  } catch (e) {
    showToast(String(e));
  }
}

async function compact(sessionId: string, name?: string): Promise<void> {
  try {
    const sent = await pending.run(name, () => invoke("compact_session", { sessionId }).then(() => true));
    if (!sent) return;
    showToast("Sent /compact to the terminal");
  } catch (e) {
    showToast(String(e));
  }
}

async function closeSession(card: Card, name?: string): Promise<void> {
  try {
    const closed = await pending.run(name, () => invoke("close_session", { sessionId: card.sessionId }).then(() => true));
    if (!closed) return;
    showToast(`Closed ${card.name}`);
  } catch (e) {
    showToast(String(e));
  }
}

async function openPr(sessionId: string, name?: string): Promise<void> {
  try {
    await pending.run(name, () => invoke("open_pr", { sessionId }));
  } catch (e) {
    showToast(String(e));
  }
}

function act(target: Element): void {
  const action = cardActionFor(target);
  if (!action) return;
  const card = cards.find((c) => c.sessionId === action.sessionId);
  if (!card) return;
  const name = pendingName(target);
  if (action.kind === "terminal") {
    if (card.machine) showToast(remoteTerminalToast(card));
    else void focus(card.pid, name);
  } else if (action.kind === "pr") void openPr(card.sessionId, name);
  else if (action.kind === "compact") void compact(card.sessionId, name);
  else if (action.kind === "close") void closeSession(card, name);
  else if (action.kind === "stop") void stop(card, target, name);
  else if (action.kind === "answer") void answer(card, action.questionIndex, { kind: "option", index: action.optionIndex }, target, name);
  else if (action.kind === "tick") tickOnCard(card, action.questionIndex, action.optionIndex, target);
  else if (action.kind === "send-ticks") void answer(card, action.questionIndex, { kind: "options", indexes: sessionTicks.ticked(card, action.questionIndex) }, target, name);
  else {
    closeNewSession();
    void openModal(card);
  }
}

/** Stop from a card; the button stays disabled until the card moves on, or comes back on an error. */
async function stop(card: Card, target: Element, name?: string): Promise<void> {
  const button = target.closest<HTMLButtonElement>("button[data-action=stop]");
  if (!button) return;
  try {
    const outcome = await pending.run(name, () => stopGuard.stop(card, button));
    if (outcome === "sent") showToast(`Sent Stop to ${card.name}`);
  } catch (e) {
    showToast(String(e));
    paint();
  }
}

async function answer(card: Card, questionIndex: number, pick: Pick, button: Element, name?: string): Promise<void> {
  if (pick.kind === "options" && pick.indexes.length === 0) return;
  try {
    const outcome = await pending.run(name, () => answerGuard.pick(card, questionIndex, pick, button as HTMLElement));
    if (outcome === undefined || outcome === "dropped") return;
    sessionTicks.clear(card);
    progress.advance(card);
    paint();
  } catch (e) {
    showToast(String(e));
  }
}

/** Debug mode, as last read from the config; the board filter (Maya's own card) reads it. */
let debugMode = false;

/** Show or hide the Debug tab; hiding it while it is open returns to Sessions. */
export function applyDebugMode(on: boolean): void {
  debugMode = on;
  for (const btn of document.querySelectorAll<HTMLElement>("[data-tab=debug]")) btn.hidden = !on;
  if (!on && tabs?.current() === "debug") tabs.show("sessions");
  paint();
}

export const isDebugMode = (): boolean => debugMode;

/** My Work's Start prompt from Settings; "" for the built-in one. */
let actionPrompt = "";

/** The settings the page acts on itself: debug mode and the Start prompt. */
async function loadDebugMode(): Promise<void> {
  try {
    const cfg = await invoke<{ debugMode?: boolean; actionPrompt?: string }>("get_config");
    actionPrompt = cfg.actionPrompt ?? "";
    applyDebugMode(cfg.debugMode === true);
  } catch {
    /* no config yet: the Debug tab stays as the page has it */
  }
}

async function start(): Promise<void> {
  // A quit held because it would stop a working Native session. First, so
  // that nothing failing below can leave a quit held with no question.
  await listen<{ names: string[] }>("quit-confirm", (e) => {
    void askQuit(e.payload.names, false)
      .then((yes) => (yes ? invoke("quit_confirmed") : undefined))
      .catch((err) => showToast(String(err)));
  });
  void initSettings();
  void updates.init();
  void initMute();
  void initVoice();
  initChat();
  void initDebug();
  // After the first-run dialog, so it never covers it.
  void maybeShowFirstRun().then(() => showWhatsNew(invoke, document.getElementById("modal-host")));
  void maybeShowKeysNotice(() => {
    document.dispatchEvent(new CustomEvent(OPEN_SETTINGS_GROUP, { detail: "keyboard" }));
    tabs?.show("settings");
  });
  const searchHost = document.getElementById("session-search");
  if (searchHost) search = makeSessionSearch(searchHost, () => paint());
  const rememberedHost = document.getElementById("remembered");
  if (rememberedHost) initRemembered(rememberedHost);
  // The search box serves Sessions and My Work, and the banner Sessions; both sit outside the panes.
  tabs = makeTabs((tab) => {
    if (searchHost) searchHost.hidden = tab !== "sessions" && tab !== "mywork";
    if (tab === "sessions" || tab === "mywork") search?.setTab(tab);
    if (rememberedHost) rememberedHost.hidden = tab !== "sessions";
    panes.shown(tab);
    searchCount();
  });
  void loadDebugMode();
  window.addEventListener("maya:config-changed", () => void loadDebugMode());
  // Cmd+F (Ctrl+F) searches Sessions or My Work, unless a dialog is open over them.
  window.addEventListener("keydown", (ev) => {
    const tab = tabs?.current();
    if (ev.key.toLowerCase() === "f" && (ev.metaKey || ev.ctrlKey) && !ev.shiftKey && !ev.altKey && (tab === "sessions" || tab === "mywork") && !document.getElementById("modal-host")?.childElementCount) {
      ev.preventDefault();
      search?.focus();
    }
  });
  document.getElementById("reviews")?.addEventListener("click", (ev) => void reviewAction(ev.target as Element));
  await listen<ReviewState>("reviews", (e) => {
    reviews = e.payload;
    paintReviews();
    paintMyWork();
  });
  paintReviews();
  document.getElementById("issues")?.addEventListener("click", (ev) => void workItemAction(ev.target as Element));
  await listen<WorkItemsState>("work-items", (e) => {
    workItems = e.payload;
    paintWorkItems();
  });
  paintWorkItems();
  void invoke<WorkItemsState>("list_work_items").then((w) => {
    workItems = w;
    paintWorkItems();
  }).catch((e) => showToast(String(e)));
  document.getElementById("deployments")?.addEventListener("click", (ev) => void deploymentAction(ev.target as Element));
  await listen<DeploymentState>("deployments", (e) => {
    deployments = e.payload;
    paintDeployments();
    paintMyWork();
  });
  paintDeployments();
  void invoke<DeploymentState>("list_deployments").then((d) => {
    deployments = d;
    paintDeployments();
  }).catch((e) => showToast(String(e)));
  void invoke<ReviewState>("list_review_prs").then((r) => {
    reviews = r;
    paintReviews();
  });
  void invoke<string>("clones_dir").then((d) => {
    clonesDir = d;
    paintReviews();
  }).catch(() => undefined);
  const board = document.getElementById("board");
  if (board) {
    wireCards(
      board,
      cardDeps(guard, (at) => {
        pointer = at;
      }),
    );
  }
  // My Work: its list comes from the backend ("work"), its cards from the sessions.
  await listen<RoutinesView>("routines", (e) => setRoutines(e.payload));
  void invoke<RoutinesView>("routines_view").then(setRoutines).catch(() => {});
  // Custom agents name a routine's agent; the picker's own listing has them.
  void invoke<{ custom?: CustomAgent[] }>("list_agents", { machine: "" }).then((r) => { routineAgents = r.custom ?? []; panes.paint("routines"); }).catch(() => {});
  // The running timer ticks each second, only while one runs.
  setInterval(() => { if (anyRunning(routines)) panes.paint("routines"); }, 1000);
  await listen<WorkView>("work", (e) => {
    work = e.payload;
    paintMyWork();
  });
  void invoke<WorkView>("work_state").then((w) => {
    work = w;
    paintMyWork();
  }).catch((e) => showToast(String(e)));

  // A Native session started or resumed here opens its terminal at once, in place of any open dialog.
  setNativeOpener((term, dir) => {
    closeNewSession();
    closeResume();
    openTermViewer(term, dir);
  });
  // A Native session that ended before it showed on the board says what it printed last.
  await listen<{ term: number; dir: string; lines: string[] }>("native-ended", (e) => showToast(endedText(e.payload.dir, e.payload.lines), 10_000));
  // "Show me …" by voice for a session in a terminal Maya hosts.
  await listen<{ pid: number }>("open-session", (e) => void openNative(e.payload.pid));
  // A click on a banner about a tab (My Work) opens that tab; a tab this page lacks is ignored.
  await listen<string>("open-tab", (e) => {
    if (document.querySelector(`[data-tab="${CSS.escape(e.payload)}"]`)) tabs?.show(e.payload as Tab);
  });
  // A click on a session's banner opens that session, if it still runs.
  await listen<{ sessionId: string; machine: string | null }>("open-card", (e) => {
    const card = bannerCard(cards, e.payload.sessionId, e.payload.machine);
    if (!card) return;
    closeNewSession();
    closeResume();
    void openModal(card);
  });
  await listen<Card[]>("sessions", (e) => {
    cards = e.payload;
    for (const c of cards) if (c.state !== "awaiting") progress.reset(c.sessionId);
    for (const id of known) if (!cards.some((c) => c.sessionId === id)) progress.reset(id);
    known = new Set(cards.map((c) => c.sessionId));
    paint();
    paintReviews();
    paintWorkItems();
    refreshModal(cards);
  });
  cards = await invoke<Card[]>("list_sessions");
  paint();
  setInterval(() => { paint(); paintReviews(); paintWorkItems(); paintDeployments(); }, 10_000); // refresh the age labels
}

void start();
