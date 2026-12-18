import { iconButton } from "./icons";

export type CardState = "awaiting" | "working" | "completed" | "idle";
/** "text" is a question asked in prose at the end of a turn: no picker, reply through the inbox. */
export type AwaitKind = "question" | "plan" | "permission" | "text";

export interface Choice {
  label: string;
  description: string;
}

export interface Question {
  question: string;
  header: string;
  options: Choice[];
  multiSelect: boolean;
  /** The terminal's row for answering in your own words, when it has one. */
  own?: { label: string; row: number };
  /** The terminal's row for setting the question aside ("Chat about this"). */
  chatRow?: number;
}

/** One answer to a question, as `answer::Pick` takes it: an option, several (multi-select), the user's own words, or Chat about this. */
export type Pick = { kind: "option"; index: number } | { kind: "options"; indexes: number[] } | { kind: "own"; text: string } | { kind: "chat" };

/** The agent runner behind a session; "other" is one this build does not know. */
export type Harness = "claude-code" | "codex" | "antigravity" | "grok" | "kiro" | "opencode" | "other";

/** A shell command that starts an agent of `kind`, kept per machine. */
export interface CustomAgent {
  id: string;
  command: string;
  kind: Harness;
  configDir?: string;
}

/** What `save_custom_agent` returns: the agent, and a note when Maya could not add her hooks to its config folder. */
export interface SavedCustomAgent {
  agent: CustomAgent;
  note?: string | null;
}

export type GitProvider = "github" | "gitlab";

export interface PullRequest {
  number: number;
  url: string;
  /** "open", "draft", "merged" or "closed". */
  state: string;
  /** Absent from an older Maya, which only knew GitHub. */
  forge?: GitProvider;
}

/** `#451` on GitHub, `!12` on GitLab. */
export function prRef(pr: { forge?: GitProvider; number: number }): string {
  return `${pr.forge === "gitlab" ? "!" : "#"}${pr.number}`;
}

export interface ContextUsage {
  used: number;
  window: number;
  /** 0 to 100. */
  percent: number;
}

/** From this percentage the board offers to compact the session. */
export const COMPACT_AT = 75;

export function contextBand(percent: number): "low" | "mid" | "high" {
  return percent >= COMPACT_AT ? "high" : percent >= 50 ? "mid" : "low";
}

/** "124k" or "1M": tokens rounded for a tooltip. */
export function formatTokens(n: number): string {
  if (n >= 1_000_000 && n % 1_000_000 === 0) return `${n / 1_000_000}M`;
  return `${Math.round(n / 1000)}k`;
}

/** A vertical meter along a card's edge, filled to the context percentage. */
export function compactButton(className = "card__btn", name?: string): HTMLButtonElement {
  const b = iconButton("compact", "Compact context", className);
  b.dataset.action = "compact";
  if (name) b.dataset.pending = name;
  b.title = "Compact context: types /compact into the session's terminal";
  return b;
}

/** A pull request waiting on the user, from the Pull Requests tab. */
export interface ReviewPr {
  number: number;
  forge: GitProvider;
  /** The repo's full path (owner/name, or group/sub/name). */
  repo: string;
  title: string;
  author: string;
  url: string;
  isDraft: boolean;
  updatedAt: string;
  reasons: ("review" | "assigned")[];
  /** The user's own review; null when not reviewed yet, or their own PR. */
  myReview: ReviewMark | null;
  /** What other people (not bots, nor the author) decided on it; null before any review. */
  prReview: ReviewMark | null;
  /** Who gave `prReview`. */
  prReviewers: string[];
  /** Everyone asked to review and where each stands, what waits on someone first. */
  reviewers?: Reviewer[];
  /** Copilot's review; absent or null when Copilot is not involved. */
  copilot?: CopilotReview | null;
  /** Commits the branch is behind its base. Null when unknown: not a claim that it is up to date. */
  behindBy?: number | null;
  /** The base branch the behind count is measured against. */
  baseRef?: string;
  /** The repo's clone addresses from the forge's API; the page does not use them. */
  sshUrl?: string | null;
  httpsUrl?: string | null;
}

export type ReviewMark = "approved" | "commented" | "changesRequested";

/** Where one reviewer stands; `awaiting` is a review asked for that has not come. */
export type ReviewerState = ReviewMark | "awaiting";

export interface Reviewer {
  /** A GitHub handle, or the team's name when `team`. */
  login: string;
  state: ReviewerState;
  /** A team asked to review, not a person. */
  team: boolean;
}

/** Copilot's review of a PR. */
export interface CopilotReview {
  /** Asked for a review it has not given yet. */
  running: boolean;
  /** The comments its latest review left. */
  comments: number;
}

export interface ForgeError {
  forge: GitProvider;
  /** The whole line, e.g. "GitLab check failed: …". */
  message: string;
}

export interface ReviewState {
  prs: ReviewPr[];
  errors: ForgeError[];
  /** Neither GitHub nor GitLab is switched on. */
  off: boolean;
  fetchedAt: number | null;
}

export interface DeployEnvironment { id: number; name: string }
export interface DeployBlocker { runId: number; sha: string; title: string; url: string }
export type RunWait = { kind: "approval"; environments: DeployEnvironment[] } | { kind: "blocked"; by: DeployBlocker | null };
export interface DeploymentRun {
  repo: string;
  runId: number;
  runNumber: number;
  workflow: string;
  branch: string;
  sha: string;
  title: string;
  actor: string;
  url: string;
  since: string;
  wait: RunWait;
}
export interface DeploymentState {
  runs: DeploymentRun[];
  /** Still waiting, but left to someone else: off the list and the count. */
  dismissed: DeploymentRun[];
  error: string | null;
  off: boolean;
  assistant: boolean;
  fetchedAt: number | null;
}

export interface Card {
  sessionId: string;
  pid: number;
  name: string;
  cwd: string;
  state: CardState;
  stateSince: number;
  snippet: string;
  awaiting: { kind: AwaitKind; detail: string; questions: Question[] } | null;
  hasInbox: boolean;
  harness: Harness;
  /** The PR for the session directory's branch, once looked up. */
  pr: PullRequest | null;
  /** Context window usage after the last assistant turn. */
  context: ContextUsage | null;
  /** The assistant machine this card came from; absent or null for a local session. */
  machine?: string | null;
  /** That machine's IP address as the main sees it; absent for a local session. */
  machineAddress?: string | null;
  /** That machine's platform as it reported it (`macos`, `linux`, `windows`); absent for a local session. */
  machinePlatform?: string | null;
  /** The assistant's tmux session name for this card, if it has one. */
  terminal?: string | null;
  /** The model the session runs on, when its agent says (OpenCode's provider/model). */
  model?: string | null;
  /** The branch checked out in `cwd`, from the same lookup as the PR; absent until looked up. */
  branch?: string | null;
  /** True when the machine has not reported for a while or is disconnected. */
  stale?: boolean;
  /** Maya's own resident session: shown only in debug mode and never counted. */
  brain?: boolean;
  /** Running in a terminal Maya hosts herself, not in one of the user's terminal apps. */
  native?: boolean;
  /** Working only because a background shell outlived the turn: there is no turn to stop. */
  shell?: boolean;
  /** Tokens and cost the session has used so far, when its agent reports them. */
  usage?: SessionUsage | null;
  /** The account's usage limits as last read. */
  limits?: AccountLimits | null;
  /** The line the agent's own status line shows. */
  statusLine?: string | null;
  /** This card's live terminal can be opened from the Maya showing it. */
  live?: boolean;
  /** How long the session's transcript is, in bytes, when its Maya reads one: an open window reads the history again once it moved. */
  transcriptSize?: number | null;
}

export interface TokenCounts {
  input: number;
  cachedInput: number;
  cacheWrite: number;
  output: number;
}

export interface Cost {
  /** Millionths of the unit. */
  micros: number;
  unit: "usd" | "credits";
  estimated: boolean;
  models: string[];
}

export interface SessionUsage extends TokenCounts {
  cost: Cost | null;
}

export interface LimitWindow {
  label: string;
  percent: number;
  /** Epoch seconds when the window resets, when known. */
  resetsAt: number | null;
}

export interface AccountLimits {
  account: string | null;
  windows: LimitWindow[];
  readAt: number;
}

/** The PR button: "PR #12" ("MR !12" on GitLab), with the state and URL in its tooltip. */
export function prButton(pr: PullRequest, className = "card__btn"): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = className;
  b.dataset.action = "pr";
  b.textContent = `${pr.forge === "gitlab" ? "MR" : "PR"} ${prRef(pr)}`;
  b.title = `${pr.state} · ${pr.url}`;
  return b;
}

export const COLUMNS: { state: CardState; title: string }[] = [
  { state: "idle", title: "Idle" },
  { state: "working", title: "Working" },
  { state: "awaiting", title: "Awaiting Decision" },
  { state: "completed", title: "Completed" },
];

/** One line of an edit's diff; `line` is its number in the new file (the old one for a removal), when known. */
export interface DiffLine {
  op: "add" | "del" | "same" | "other";
  line?: number | null;
  text: string;
}

export interface Turn {
  kind: "user" | "assistant" | "tool" | "peer";
  /** A compaction or an interrupt, sent as a tool line so older Mayas can read it. */
  notice?: boolean;
  text: string;
  /** A tool call's result: at most 200 lines, 40 from another machine. */
  output?: string | null;
  /** Lines in the whole result before any cap; absent from an older Maya. */
  outputLines?: number;
  /** The tool call failed. */
  isError?: boolean;
  /** An edit's lines: at most 200, 40 from another machine. */
  diff?: DiffLine[] | null;
  /** Lines the whole edit adds and removes. */
  added?: number;
  removed?: number;
}

export const STATE_LABEL: Record<CardState, string> = {
  awaiting: "Awaiting Decision",
  working: "Working",
  completed: "Completed",
  idle: "Idle",
};

const PLATFORM_NAMES: Record<string, string> = { macos: "macOS", linux: "Linux", windows: "Windows" };

/**
 * The remote glyph's tooltip: "Runs on <label> (<platform>), <address>".
 * The platform is left out when unknown, and the address when the label
 * already carries it. When the card has a tmux session name, it appends
 * "; attach: tmux attach -t <terminal>" so the main can say how to reach it.
 */
/**
 * The toast for a remote card's Terminal action: the main cannot focus
 * another machine's terminal, so it says where the session runs and, when
 * the card has a tmux session name, how to attach to it.
 */
export function remoteTerminalToast(card: { machine?: string | null; terminal?: string | null }): string {
  const base = `That session runs on ${card.machine ?? "another machine"}`;
  return card.terminal ? `${base}; attach: tmux attach -t ${card.terminal}` : base;
}

export function remoteTitle(machine: string, address?: string | null, platform?: string | null, terminal?: string | null): string {
  const shown = platform ? ` (${PLATFORM_NAMES[platform] ?? platform})` : "";
  const base = !address || machine.includes(`(${address})`) ? `Runs on ${machine}${shown}` : `Runs on ${machine}${shown}, ${address}`;
  return terminal ? `${base}; attach: tmux attach -t ${terminal}` : base;
}

/** A session that was running when its machine's Maya last stopped. */
export interface Remembered {
  agent: Harness;
  sessionId: string;
  dir: string;
  name: string;
  firstSeenMs: number;
  lastSeenMs: number;
  goneAtMs?: number | null;
  offered?: boolean;
  /** When it was first offered; carried for a day after. */
  offeredAtMs?: number | null;
  /** Why its last resume failed ("its folder is gone"…). */
  error?: string | null;
}

/** A banner row: `machine` is absent for this machine; `waiting` while that machine is away. */
export interface RememberedRow extends Remembered {
  machine?: string | null;
  waiting?: boolean;
}

/** What became of one row of a resume; `error` is its reason. */
export interface ResumeOutcome {
  machine?: string | null;
  agent: Harness;
  sessionId: string;
  name: string;
  error?: string | null;
}

/** How the session viewer draws a conversation. */
export type ViewerTheme = "chat" | "terminal";

/** The colours of Maya's windows; dark is the look Maya always had. */
export type ColorTheme = "dark" | "light";

/** How roomy the cards are; Compact is the default. */
export type CardSize = "compact" | "roomy" | "spacious";

/** Where new sessions open: the macOS app that opens their windows, or Native, where Maya hosts the terminal. */
export type NewSessionTerminal = "terminal" | "iterm" | "native";

/** The places a machine can open a session, as its `list_agents` reply says; absent for a Maya too old to say. */
export interface TerminalChoices {
  platform: string;
  choices: NewSessionTerminal[];
  default: NewSessionTerminal;
}

/** A repository on a forge, as a work item or a repository pick names it. */
export interface ItemRepo {
  forge: GitProvider;
  path: string;
}

/** A work item from the Work Items tab. */
export interface WorkItem {
  key: string;
  source: string;
  id: string;
  number: number | null;
  title: string;
  url: string;
  description: string;
  status: string | null;
  labels: string[];
  assignees: string[];
  author: string;
  updatedAt: string;
  /** The repository the work happens in; null when Maya must pick one. */
  repo: ItemRepo | null;
  /** The item lives in a tracker (not a repository's issues), so it names no repository. */
  tracker: boolean;
}

/** An item the user started: the folder its session works in. */
export interface Started {
  key: string;
  item: WorkItem;
  dir: string;
  startedAt: number;
}

/** One line above the Work Items tab's areas. */
export interface SourceError {
  source: string;
  message: string;
}

export interface WorkItemsState {
  items: WorkItem[];
  started: Started[];
  errors: SourceError[];
  /** Each configured custom tool's id and label. */
  sourceLabels: Record<string, string>;
  /** No Git connection is switched on. */
  gitOff: boolean;
  /** No source for work items is switched on. */
  off: boolean;
  fetchedAt: number | null;
}

/** Maya's choice of repository for an item that names none. */
export interface RepoPick {
  picked: ItemRepo | null;
  why: string;
  options: ItemRepo[];
}

/** What Start finds out before it starts. */
export interface StartCheck {
  takeover: string[];
  pick: RepoPick | null;
  branch: string;
  /** The repository Start uses without asking: a Coral item's product's only one. */
  repo: ItemRepo | null;
}

export interface WorkStarted {
  dir: string;
  nativeTerm: number | null;
  notice: string | null;
}

/** Whose issues a rule picks up. */
export type ItemAssignee = { kind: "me" } | { kind: "anyone" } | { kind: "user"; login: string };

/** One rule for the Work Items tab: the assignee, the labels and the repositories (empty = any). */
export interface ItemRule {
  assignee: ItemAssignee;
  labels: string[];
  repos: string[];
  /** Coral status ids, for a Coral rule; empty is every open status. */
  statuses?: string[];
}

/** The Work Items settings of one service, as the config stores them. */
export interface ForgeItems {
  enabled: boolean;
  rules: ItemRule[];
  statusLabels: string[];
  startStatus: string | null;
  trackerRepos: string[];
}

/** Coral Boards as a source: tags go in a rule's `labels`, product codes in its `repos`, an email in a user's `login`. */
export interface CoralItems {
  enabled: boolean;
  baseUrl: string;
  token: { kind: "stored" } | { kind: "env"; name: string };
  rules: ItemRule[];
  /** A Coral status id. */
  startStatus: string | null;
}

/** A status of Coral's global vocabulary; `sub` is true where a defect may take it. */
export interface CoralStatus {
  id: string;
  name: string;
  category: string;
  sub: boolean;
  position: number;
}

/** A user's own script that lists work items. */
export interface CustomTool {
  id: string;
  name: string;
  enabled: boolean;
  listCommand: string;
  startCommand: string;
  me: string;
}

/** `workItems` in the config; an older config lacks it. */
export interface WorkItemsConfig {
  github: ForgeItems;
  gitlab: ForgeItems;
  coral: CoralItems;
  prompt: string;
  custom: CustomTool[];
}

/** One slash command an assistant offers; `source` is "builtin", "user", "plugin", "project" or "other". */
export interface CommandInfo {
  name: string;
  description: string;
  source: string;
}

/** The commands an assistant offers, with the harness they belong to. */
export interface AgentCommands {
  harness: Harness;
  commands: CommandInfo[];
}

/** Who did something on the My Work list. */
export type CreatedBy = { kind: "you" } | { kind: "maya" } | { kind: "agent"; harness: Harness; label?: string | null };

/** The agent session an action item came from. */
export interface ActionSource {
  machine: string;
  dir: string;
  harness: Harness;
  session?: string | null;
  label?: string | null;
}

/** One thing to do; times are epoch milliseconds. */
export interface ActionItem {
  id: string;
  title: string;
  detail?: string | null;
  link?: string | null;
  source?: ActionSource | null;
  createdBy: CreatedBy;
  /** Who wrote the title as it stands; absent from an older Maya. */
  titleBy?: CreatedBy;
  createdAt: number;
  updatedAt: number;
  /** When it comes due, epoch ms; absent or null when it has no due time. */
  due?: number | null;
  closed?: { how: "done" | "deleted"; by: CreatedBy; at: number } | null;
}

/** A row that finished by itself, kept for a day. */
export interface RecentDone {
  kind: "review" | "myPr" | "deployment";
  key: string;
  title: string;
  line: string;
  why: string;
  at: number;
}

export interface WorkSnapshot {
  actions: ActionItem[];
  prs: ReviewPr[];
  deployments: DeploymentRun[];
  recent: RecentDone[];
  errors: ForgeError[];
  deploymentsChecked: boolean;
}

/** What the page gets over `"work"` and `work_state`. */
export interface WorkView {
  snapshot: WorkSnapshot;
  mainTooOld: boolean;
  role: "main" | "assistant" | "standalone";
  canAnswerDeployments: boolean;
  notice: string | null;
  /** This Maya's name, as an item's `source.machine` names it; absent on the phone. */
  machine?: string;
}

/** When a routine runs, in this machine's local time (core `routine::Schedule`). Days: bit 0 Monday … bit 6 Sunday, 0 for every day. */
export type RoutineSchedule =
  | { kind: "every"; minutes: number; window?: { from: number; to: number } | null; days: number }
  | { kind: "at"; times: number[]; days: number }
  | { kind: "once"; at: number }
  | { kind: "manual" };

export interface Routine {
  id: string;
  name: string;
  instructions: string;
  agent: Harness;
  custom?: string | null;
  model?: string | null;
  folder?: string | null;
  /** The agent is Maya herself: at each run the instructions go to her brain as a message. Absent when false. */
  herself?: boolean;
  schedule: RoutineSchedule;
  limitMin: number;
  enabled: boolean;
  createdAt: number;
}

export type RunOutcome = "running" | "done" | "failed" | "timedOut" | "stopped" | "skipped";

export interface RunRecord {
  id: string;
  routine: string;
  started: number;
  ended?: number | null;
  outcome: RunOutcome;
  summary?: string | null;
  costUsd?: number | null;
  error?: string | null;
  late: boolean;
  trigger: "schedule" | "runNow" | "answer";
  notes: string[];
}

/** A question a routine's run asked the user (`ask_user`). */
export interface RoutineQuestion {
  id: string;
  routine: string;
  run: string;
  question: string;
  options: string[];
  at: number;
}

export interface RoutineRow {
  routine: Routine;
  scheduleText: string;
  next: number | null;
  last: RunRecord | null;
  running: { run: string; started: number } | null;
  failures: number;
  reachesMaya: boolean;
}

export interface RoutinesView {
  routines: RoutineRow[];
  waiting: RoutineQuestion[];
  /** This Maya runs the routines; false when another Maya on this machine does. */
  scheduler: boolean;
  /** This Maya runs the brain, so a routine can have Maya (herself) as its agent. */
  herself?: boolean;
  /** This Maya's name; "" or absent when there is none. */
  machine?: string;
  /** The other machines' routines, from the main. */
  others?: MachineRoutines[];
  /** Set by the phone's backend: no section of its own, no New routine. */
  phone?: boolean;
  /** False on an assistant: other machines' questions and logs cannot be answered or read here. Absent means true. */
  answersOthers?: boolean;
}

/** A banner a routine raised, carried in its machine's copy so every Maya and the phone can show it. */
export interface RoutineAlert {
  id: string;
  at: number;
  title: string;
  body: string;
  speak?: string;
}

/** One other machine's routines, as the main merged them. */
export interface MachineRoutines {
  machine: string;
  away?: boolean;
  routines: RoutineRow[];
  waiting: RoutineQuestion[];
  scheduler: boolean;
  alerts?: RoutineAlert[];
}

/** A request on a routine of another machine (`routine_on`). */
export type RoutineOp =
  | { op: "runNow"; id: string }
  | { op: "setEnabled"; id: string; enabled: boolean }
  | { op: "stop"; id: string }
  | { op: "answer"; id: string; answer: string }
  | { op: "dismiss"; id: string }
  | { op: "history"; id: string }
  | { op: "log"; id: string; run: string };
