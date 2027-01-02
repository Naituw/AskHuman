// Unified `@` mention in Popup reply boxes (docs/specs/todo-collaboration.md D9, docs/specs/agent-refs.md §6.3):
// detects the `@word` before the caret, groups and filters Agent sessions (children -> sessions) alongside project
// todos, and builds the pointer-only Markdown link replacement. Pure, so all rules can be unit-tested in isolation.
import { agentKindLabel, agentLink } from "../../lib/agentRefs";
import { todoLink } from "../../lib/todoRefs";
import type { AgentMentionItem, TodoEntry } from "../../lib/types";

/** The longest word after `@` that still counts as a search: beyond it the person is writing something else. */
export const MENTION_QUERY_MAX = 40;
/** How many rows the menu lists at once; the rest are reached by typing more of the query. */
export const MENTION_ROWS_MAX = 50;

/** Ordered group sections inside the unified `@` mention menu (Spec §6.3). */
export type MentionGroupKey = "children" | "sessions" | "todos";

export interface TodoMentionItem {
  kind: "todo";
  id: string;
  group: "todos";
  todo: TodoEntry;
}

export interface AgentSessionMentionItem {
  kind: "agent";
  id: string;
  group: "children" | "sessions";
  agent: AgentMentionItem;
}

export type MentionItem = TodoMentionItem | AgentSessionMentionItem;

/** Type guard distinguishing normalized {@link MentionItem} wrappers from legacy raw {@link TodoEntry} inputs. */
export function isMentionItem(value: MentionItem | TodoEntry): value is MentionItem {
  return "kind" in value && (value.kind === "todo" || value.kind === "agent");
}

/** Normalize either a {@link MentionItem} or a legacy raw {@link TodoEntry} into a {@link MentionItem}. */
export function normalizeMentionItem(value: MentionItem | TodoEntry): MentionItem {
  if (isMentionItem(value)) return value;
  return { kind: "todo", id: value.id, group: "todos", todo: value };
}

/** The word being typed: where its `@` is, and what follows it. */
export interface MentionToken {
  /** Index of the `@` in the text. */
  start: number;
  /** What was typed after the `@`. */
  query: string;
}

// An `@` opens a mention at the start of a line, after white space, or after punctuation or CJK text. It does not
// open one inside an address (`me@host`, `a@b@c`): a letter, a digit or one of `._%+@-` before it makes it part of
// that word. Brackets and parentheses cannot be in the word, so the inside of a link that is already written never
// counts.
const MENTION_BEFORE_CARET = /(^|[^A-Za-z0-9._%+@-])@([^\s@\[\]()]*)$/u;

/** The mention the caret is at the end of (the field holds `text`, the caret is before index `caret`), or null. */
export function mentionTokenBefore(text: string, caret: number): MentionToken | null {
  const before = text.slice(0, Math.max(0, Math.min(caret, text.length)));
  // A mention never spans lines, so only the line the caret is on has to be looked at.
  const lineStart = before.lastIndexOf("\n") + 1;
  const found = MENTION_BEFORE_CARET.exec(before.slice(lineStart));
  if (!found) return null;
  const query = found[2];
  if ([...query].length > MENTION_QUERY_MAX) return null;
  return { start: lineStart + found.index + found[1].length, query };
}

/** The todos whose words contain what was typed, in the order of the queue. Nothing typed offers them all. */
export function mentionMatches(todos: readonly TodoEntry[], query: string): TodoEntry[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...todos];
  return todos.filter((todo) => todo.text.toLowerCase().includes(needle));
}

function matchesAgentQuery(agent: AgentMentionItem, needle: string): boolean {
  if (!needle) return true;
  const haystacks = [
    agent.title,
    agent.spawnLabel,
    agent.kind,
    agentKindLabel(agent.kind),
    agent.shortId,
    agent.sessionId,
  ];
  return haystacks.some((value) => value?.toLowerCase().includes(needle));
}

function compareAgentMention(a: AgentMentionItem, b: AgentMentionItem): number {
  const aEnded = a.state === "ended" ? 1 : 0;
  const bEnded = b.state === "ended" ? 1 : 0;
  if (aEnded !== bEnded) return aEnded - bEnded;
  if (b.lastActivity !== a.lastActivity) return b.lastActivity - a.lastActivity;
  const byKind = a.kind.localeCompare(b.kind);
  if (byKind !== 0) return byKind;
  return a.sessionId.localeCompare(b.sessionId);
}

/**
 * Group and filter Agent sessions and project todos per Spec §6.3:
 * 1. Child sessions of `currentSessionId` (active before ended, newest `lastActivity` first)
 * 2. Other sessions on the same host (active before ended, newest `lastActivity` first; excluding
 *    `currentSessionId` when query is empty, included if explicitly matched by query)
 * 3. Project todos (existing queue order)
 */
export function unifiedMentionMatches(opts: {
  todos: readonly TodoEntry[];
  agents?: readonly AgentMentionItem[];
  currentSessionId?: string | null;
  query: string;
}): MentionItem[] {
  const needle = opts.query.trim().toLowerCase();
  const currentSid = opts.currentSessionId?.trim() ?? "";
  const children: AgentMentionItem[] = [];
  const sessions: AgentMentionItem[] = [];

  for (const agent of opts.agents ?? []) {
    const isSelf = currentSid !== "" && agent.sessionId === currentSid;
    if (isSelf && !needle) continue;
    if (!matchesAgentQuery(agent, needle)) continue;
    const isChild =
      currentSid !== "" &&
      !isSelf &&
      (agent.supervisorSessionId === currentSid || agent.parentSessionId === currentSid);
    if (isChild) children.push(agent);
    else sessions.push(agent);
  }

  children.sort(compareAgentMention);
  sessions.sort(compareAgentMention);
  const matchedTodos = mentionMatches(opts.todos, opts.query);

  return [
    ...children.map(
      (agent): AgentSessionMentionItem => ({
        kind: "agent",
        id: `${agent.kind}:${agent.sessionId}`,
        group: "children",
        agent,
      }),
    ),
    ...sessions.map(
      (agent): AgentSessionMentionItem => ({
        kind: "agent",
        id: `${agent.kind}:${agent.sessionId}`,
        group: "sessions",
        agent,
      }),
    ),
    ...matchedTodos.map(
      (todo): TodoMentionItem => ({
        kind: "todo",
        id: todo.id,
        group: "todos",
        todo,
      }),
    ),
  ];
}

/** The first line of a todo's words: what a row of the menu shows. */
export function mentionRowText(todo: TodoEntry): string {
  const line = todo.text.split(/\r?\n/).find((candidate) => candidate.trim() !== "");
  return (line ?? todo.text).trim();
}

/** Primary display text for an Agent session row in the `@` mention menu. */
export function agentMentionDisplayTitle(agent: AgentMentionItem): string {
  return agent.title?.trim() || agent.spawnLabel?.trim() || agent.shortId;
}

/** Subtle secondary metadata for an Agent session row (distinct spawn label, workspace basename, or short ID). */
export function agentMentionMeta(agent: AgentMentionItem): string {
  const title = agent.title?.trim() ?? "";
  const spawn = agent.spawnLabel?.trim() ?? "";
  if (title && spawn && spawn !== title) return spawn;
  const cwd = agent.cwd?.trim().replace(/[\\/]+$/, "") ?? "";
  if (cwd) {
    const base = cwd.split(/[\\/]/).pop();
    if (base) return base;
  }
  return agent.shortId.slice(0, 8);
}

/** Pointer-only Markdown link written into the reply box when an item is picked. */
export function mentionItemLink(item: MentionItem | TodoEntry): string {
  const normalized = normalizeMentionItem(item);
  if (normalized.kind === "todo") {
    return todoLink(normalized.todo.text, normalized.todo.id);
  }
  const { agent } = normalized;
  return agent.ref || agentLink(agent.kind, agent.shortId, agent.title ?? agent.spawnLabel);
}

/** A replacement in the field: `[start, end)` becomes `insert`. */
export interface MentionEdit {
  start: number;
  end: number;
  insert: string;
}

/**
 * What replaces the `@word` before the caret when an item is picked: the pointer link. A space follows it so the
 * person can carry on typing, unless one is already there.
 */
export function mentionEdit(text: string, token: MentionToken, caret: number, link: string): MentionEdit {
  const after = text.slice(caret);
  const spaced = after === "" || !/^\s/u.test(after);
  return { start: token.start, end: caret, insert: spaced ? `${link} ` : link };
}
