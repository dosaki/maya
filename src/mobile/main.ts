// The phone's page: the desktop's board, cards, modal and dialogs over the
// commands the mobile crate serves, laid out one to four columns wide.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { cardActionFor } from "../actions";
import { answerGuard, stopGuard } from "../answer";
import { renderBoard, swapBoard } from "../board";
import { makeClickGuard, paintUnder } from "../clickguard";
import { initChat } from "../chat";
import { initDebug } from "../debug";
import { setLocalMachine } from "../machines";
import { morph } from "../morph";
import { renderMyWork, type MyWorkDeps } from "../mywork";
import { closeModal, onSessionWindowClosed, openModal, refreshModal, sessionWindowOpen, setComposerOptions, setOnDismiss, setPanelResizable, setProgress } from "../modal";
import { closeNewSession, openNewSession } from "../newsession";
import { sessionTicks, nextEnableDelay, tickOnCard } from "../options";
import { coveredBy, makePanes, repaintWhenUncovered } from "../panes";
import { makeProgress } from "../progress";
import { initRemembered } from "../remembered";
import { closeResume, openResume } from "../resume";
import { makeTabs, type Tab } from "../tabs";
import { showToast } from "../toast";
import type { Card, CardState, Pick, RoutinesView, WorkView } from "../types";
import { updates } from "../update";
import { makeCardHistory } from "./card-history";
import { chatTabShown } from "./chat-tab";
import { initVoice } from "./voice";
import { setEnterAddsLine } from "../keys";
import { keepFocusedAboveKeyboard } from "./keyboard";
import { closeOverlays, closeOverlaysOnTabTaps } from "./overlays";
import { homeTab, MY_WORK_TAP, myWorkTabShown, openWorkTarget, workCounts } from "./mywork-tab";
import { initNetwork } from "./network";
import { ROUTINES_TAP, routinesTabShown } from "./routines-tab";
import { anyRunning, renderRoutines, waitingCount as routinesWaiting, type RoutinesDeps } from "../routines";
import { watchTaps } from "./notify-tap";
import { initSetup } from "./setup";
import { showWhatsNew } from "../whatsnew";
import { activeColumn, columnWidth, columnsFor, openingColumn, renderStrip, renderWorkStrip, scrollLeftFor, visibleColumns, wireWorkStrip, type WorkColumn } from "./strip";

setLocalMachine(false);
setComposerOptions({ attachButton: true, keyboardHints: false, terminalKeys: true, builtinCommands: true });
// Its on-screen keyboard's Enter adds a line; the Send button sends.
setEnterAddsLine(true);
// A session is a pane under the top bar, sized by the page, not a window to drag.
setPanelResizable(false);

let cards: Card[] = [];
let opened = false;
let pendingTap: string | null = null;
let colWidth = 0;
let columns = 1;
const guard = makeClickGuard();
const progress = makeProgress();
setProgress(progress);
let retry: ReturnType<typeof setTimeout> | undefined;
let enableTimer: ReturnType<typeof setTimeout> | undefined;
let known = new Set<string>();
let tabs: ReturnType<typeof makeTabs> | null = null;
/** The Join card, shown in place of the columns while the phone is not joined to a main. */
let stopped: HTMLElement | null = null;
const cardHistory = makeCardHistory();
setOnDismiss(() => cardHistory.dismissed());
/** The main's My Work, once the hub has said it. */
let work: WorkView | null = null;
/** The My Work column its strip shows. */
let routines: RoutinesView | null = null;
/** Every act on the phone is on another machine's routine: it goes through the main. */
const routinesDeps: RoutinesDeps = {
  invoke: (cmd, args) => invoke(cmd, args),
  openForm: () => {},
  toast: (text) => showToast(text),
};

function drawRoutines(): void {
  const host = document.getElementById("routines");
  if (host && routines) renderRoutines(host, routines, Date.now(), routinesDeps);
}

function setRoutines(v: RoutinesView): void {
  routines = v;
  tabs?.setRoutineCount(routinesWaiting(v));
  panes.paint("routines");
}

let workColumn: WorkColumn = "todo";
/** The tab that shows the sessions: My Work while joined to a main, Sessions (with its Join card) before. */
let home: "mywork" | "sessions" = "sessions";
const workGuard = makeClickGuard();
let workPointer: { x: number; y: number } | null = null;
let workRetry: ReturnType<typeof setTimeout> | undefined;

function boardEl(): HTMLElement | null {
  return document.querySelector<HTMLElement>("#board .board");
}

function counts(): Record<CardState, number> {
  const c = { idle: 0, working: 0, awaiting: 0, completed: 0 };
  for (const card of cards) c[card.state] += 1;
  return c;
}

/** Re-measures the columns for the viewport and keeps the active column in view. */
function layout(): void {
  const host = document.getElementById("board");
  if (!host) return;
  const width = host.clientWidth || window.innerWidth;
  const before = colWidth ? activeColumn(boardEl()?.scrollLeft ?? 0, colWidth) : null;
  columns = columnsFor(width);
  colWidth = columnWidth(width, columns);
  host.style.setProperty("--col-w", `${colWidth}px`);
  const board = boardEl();
  if (board && before !== null) board.scrollLeft = scrollLeftFor(before, colWidth);
  paintStrip();
}

function paintStrip(): void {
  const host = document.getElementById("strip-host");
  if (!host) return;
  const active = activeColumn(boardEl()?.scrollLeft ?? 0, colWidth);
  host.replaceChildren(renderStrip(counts(), visibleColumns(active, columns), (i) => boardEl()?.scrollTo({ left: scrollLeftFor(i, colWidth), behavior: "smooth" })));
}

/**
 * The board and My Work are drawn only while their tab is on screen and no
 * session covers them (the phone shows one pane at a time); one that missed
 * an update is drawn once when it can be seen again.
 */
const panes = makePanes<Tab>(() => tabs?.current() ?? null, { sessions: drawBoard, mywork: drawMyWork, routines: drawRoutines }, coveredBy(sessionWindowOpen));
repaintWhenUncovered(panes, onSessionWindowClosed);

function paint(): void {
  panes.paint("sessions");
}

function drawBoard(): void {
  if (!guard.canPaint(Date.now())) {
    if (!retry) retry = setTimeout(() => { retry = undefined; paint(); }, 200);
    return;
  }
  const host = document.getElementById("board");
  if (!host) return;
  if (stopped) {
    if (host.firstElementChild !== stopped) host.replaceChildren(stopped);
    paintStrip();
    return;
  }
  swapBoard(host, renderBoard(cards, Date.now(), (c) => progress.next(c)));
  guard.markPaint(Date.now(), { movedUnderPointer: false });
  const delay = nextEnableDelay(cards, Date.now());
  if (enableTimer) clearTimeout(enableTimer);
  enableTimer = delay === null ? undefined : setTimeout(() => { enableTimer = undefined; paint(); }, delay + 50);
  const board = boardEl();
  board?.addEventListener("scroll", paintStrip, { passive: true });
  if (!opened && board && cards.length > 0) {
    opened = true;
    board.scrollLeft = scrollLeftFor(openingColumn(cards), colWidth);
  }
  paintStrip();
}

async function run(label: string, f: () => Promise<unknown>, done?: string): Promise<void> {
  try {
    await f();
    if (done) showToast(done);
  } catch (e) {
    showToast(`${label}: ${String(e)}`);
  }
}

function open(card: Card): void {
  closeNewSession();
  closeResume();
  cardHistory.opened(card.sessionId);
  void openModal(card);
}

function act(target: Element): void {
  const action = cardActionFor(target);
  if (!action) return;
  const card = cards.find((c) => c.sessionId === action.sessionId);
  if (!card) return;
  if (action.kind === "terminal") showToast(`That session runs on ${card.machine ?? "another machine"}`);
  else if (action.kind === "pr") void run("Pull request", () => invoke("open_pr", { sessionId: card.sessionId }));
  else if (action.kind === "compact") void run("Compact", () => invoke("compact_session", { sessionId: card.sessionId }), "Sent /compact to the terminal");
  else if (action.kind === "close") void run("Close", () => invoke("close_session", { sessionId: card.sessionId }), `Closed ${card.name}`);
  else if (action.kind === "stop") void stop(card, target);
  else if (action.kind === "answer") void answer(card, action.questionIndex, { kind: "option", index: action.optionIndex }, target);
  else if (action.kind === "tick") tickOnCard(card, action.questionIndex, action.optionIndex, target);
  else if (action.kind === "send-ticks") void answer(card, action.questionIndex, { kind: "options", indexes: sessionTicks.ticked(card, action.questionIndex) }, target);
  else open(card);
}

/** Stop from a card; the button stays disabled until the card moves on, or comes back on an error. */
async function stop(card: Card, target: Element): Promise<void> {
  const button = target.closest<HTMLButtonElement>("button[data-action=stop]");
  if (!button) return;
  try {
    const outcome = await stopGuard.stop(card, button);
    if (outcome === "sent") showToast(`Sent Stop to ${card.name}`);
  } catch (e) {
    showToast(`Stop: ${String(e)}`);
    paint();
  }
}

async function answer(card: Card, questionIndex: number, pick: Pick, button: Element): Promise<void> {
  if (pick.kind === "options" && pick.indexes.length === 0) return;
  try {
    const outcome = await answerGuard.pick(card, questionIndex, pick, button as HTMLElement);
    if (outcome === "dropped") return;
    sessionTicks.clear(card);
    progress.advance(card);
    paint();
  } catch (e) {
    showToast(String(e));
  }
}

const myWorkDeps: MyWorkDeps = {
  invoke: (cmd, args) => invoke(cmd, args),
  toast: (text) => showToast(text),
  review: (pr) =>
    invoke("work_review", { pr }).then(
      () => showToast(`Started a review of ${pr.repo} #${pr.number}`),
      (e) => showToast(String(e)),
    ),
  openSession: (t) => openWorkTarget(t, cards, open, showToast),
  startFor: (preset) => {
    closeResume();
    void openNewSession(preset);
  },
  // The phone's add has no folder, so its More never lists any.
  listDirs: async () => [],
  // The + and Resume do what the Sessions tab's do.
  cards: {
    guard: workGuard,
    act,
    newSession: () => {
      closeResume();
      void openNewSession();
    },
    resumeSession: () => {
      closeNewSession();
      void openResume();
    },
    pointer: (at) => {
      workPointer = at;
    },
  },
  nextFor: (c) => progress.next(c),
};

function paintMyWork(): void {
  panes.paint("mywork");
}

/** Paints the My Work strip and its shown column, patching both in place. */
function drawMyWork(): void {
  const host = document.getElementById("mywork");
  const stripHost = document.getElementById("mywork-strip");
  if (!host || !stripHost) return;
  if (!workGuard.canPaint(Date.now())) {
    if (!workRetry) workRetry = setTimeout(() => { workRetry = undefined; paintMyWork(); }, 200);
    return;
  }
  const now = Date.now();
  const strip = renderWorkStrip(workCounts(work, cards, now), workColumn);
  const old = stripHost.firstElementChild;
  if (old) morph(old, strip);
  else stripHost.append(strip);
  paintUnder(workGuard, workPointer, () => renderMyWork(host, work, cards, now, myWorkDeps, { layout: "phone", column: workColumn }));
}

function openFromTap(sessionId: string): void {
  if (sessionId === ROUTINES_TAP) {
    closeOverlays();
    tabs?.show("routines");
    return;
  }
  if (sessionId === MY_WORK_TAP) {
    // An agent's new action item: its list, over whatever was open.
    closeOverlays();
    tabs?.show("mywork");
    return;
  }
  const card = cards.find((c) => c.sessionId === sessionId);
  if (card) {
    // The card first: it takes over an open Settings group's history entry,
    // so leaving Settings goes back over nothing and cannot close the card.
    open(card);
    tabs?.show(home);
  } else {
    pendingTap = sessionId;
  }
}

async function start(): Promise<void> {
  void updates.init();
  void initDebug();
  // The column strip sits above the panes but belongs to the board: it goes when another pane shows.
  // The voice button and the remembered banner go with the sessions: on Sessions, or My Work in its place.
  const rememberedHost = document.getElementById("remembered");
  if (rememberedHost) initRemembered(rememberedHost);
  tabs = makeTabs((tab) => {
    const strip = document.getElementById("strip-host");
    if (strip) strip.hidden = tab !== "sessions";
    const withSessions = tab === "sessions" || tab === "mywork";
    const voice = document.getElementById("voice-host");
    if (voice) voice.hidden = !withSessions;
    if (rememberedHost) rememberedHost.hidden = !withSessions;
    // Not while the tabs are made: the first board waits for the sessions.
    if (tabs) panes.shown(tab);
  });
  // A session or dialog is a pane under the top bar: tapping a tab leaves none of them over the pane it shows.
  closeOverlaysOnTabTaps();
  void initVoice();
  initChat({ sendButton: true });
  const recheckNotifications = initNetwork((s) => {
    // Chat is the main's: it hides when the phone is not joined or the main stops sharing.
    const chat = document.querySelector<HTMLElement>("[data-tab=chat]");
    if (chat) chat.hidden = !chatTabShown(s);
    home = homeTab(s);
    if (!chatTabShown(s) && tabs?.current() === "chat") tabs.show(home);
    // My Work is the main's list: it shows while the phone is joined to one,
    // in place of Sessions, whose columns it holds too.
    const mywork = document.querySelector<HTMLElement>("[data-tab=mywork]");
    if (mywork) mywork.hidden = !myWorkTabShown(s);
    const routinesTab = document.querySelector<HTMLElement>("[data-tab=routines]");
    if (routinesTab) routinesTab.hidden = !routinesTabShown(s);
    if (!routinesTabShown(s) && tabs?.current() === "routines") tabs.show(home);
    const sessions = document.querySelector<HTMLElement>("[data-tab=sessions]");
    if (sessions) sessions.hidden = home === "mywork";
    const current = tabs?.current();
    if ((current === "mywork" || current === "sessions") && current !== home) tabs?.show(home);
    paint();
  });
  initSetup({
    onStopped: (view) => {
      stopped = view;
      paint();
    },
    onPermissionAsked: recheckNotifications,
  });
  layout();
  window.addEventListener("resize", layout);
  keepFocusedAboveKeyboard();
  // Android's back button pops the history entry a card pushed: close the card.
  window.addEventListener("popstate", () => closeModal());
  const board = document.getElementById("board");
  board?.addEventListener("pointerdown", () => guard.setPointerDown(true));
  for (const ev of ["pointerup", "pointercancel", "touchend"] as const) window.addEventListener(ev, () => guard.setPointerDown(false));
  board?.addEventListener("click", (ev) => {
    const target = ev.target as Element;
    if (target.closest("[data-action=new-session]")) {
      closeResume();
      void openNewSession();
      return;
    }
    if (target.closest("[data-action=resume-session]")) {
      closeNewSession();
      void openResume();
      return;
    }
    if (!guard.allowClick(Date.now())) return;
    act(target);
  });
  await listen<Card[]>("sessions", (e) => {
    cards = e.payload.filter((c) => !c.brain);
    for (const c of cards) if (c.state !== "awaiting") progress.reset(c.sessionId);
    for (const id of known) if (!cards.some((c) => c.sessionId === id)) progress.reset(id);
    known = new Set(cards.map((c) => c.sessionId));
    paint();
    paintMyWork();
    refreshModal(cards);
    if (pendingTap) {
      const id = pendingTap;
      pendingTap = null;
      openFromTap(id);
    }
  });
  const workStrip = document.getElementById("mywork-strip");
  if (workStrip) {
    wireWorkStrip(workStrip, (column) => {
      workColumn = column;
      paintMyWork();
    });
  }
  await listen<WorkView>("work", (e) => {
    work = e.payload;
    paintMyWork();
  });
  await listen<RoutinesView>("routines", (e) => setRoutines(e.payload));
  void invoke<RoutinesView>("routines_state").then(setRoutines).catch(() => {});
  setInterval(() => { if (anyRunning(routines)) panes.paint("routines"); }, 1000);
  cards = (await invoke<Card[]>("list_sessions")).filter((c) => !c.brain);
  paint();
  void invoke<WorkView>("work_state").then((w) => {
    work = w;
    paintMyWork();
  }).catch((e) => showToast(String(e)));
  // After the first board: a page under the top bar, which Back closes.
  void showWhatsNew(invoke, document.getElementById("modal-host"), undefined, window.history);
  void watchTaps(openFromTap);
  setInterval(() => {
    paint();
    paintMyWork();
  }, 10_000);
}

void start();
