import type { Composer } from "vue-i18n";
import { agentKindOf, draftOf, historyPartitionOf, noteReplyOf, workspaceNameOf } from "../../lib/history";
import { attachmentCountOf, attachmentFactsOf } from "../../lib/historyAttachments";
import { previewLine } from "../../lib/previewLine";
import type { HistoryAnswer, HistoryEntry } from "../../lib/types";

export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

function summaryOf(entry: HistoryEntry): string {
  const message = previewLine(entry.message.text);
  if (message) return message;
  for (const question of entry.questions) {
    const preview = previewLine(question.message);
    if (preview) return preview;
  }
  return entry.async ? entry.message.files[0]?.name ?? "" : "";
}

/** Only snapshot data belongs here. A rename or language change never re-reads a long answer. */
function historyRow(e: HistoryEntry) {
  const facts = attachmentFactsOf(e);
  const workspace = workspaceNameOf(e);
  const kind = agentKindOf(e);
  const { ref, token } = historyPartitionOf(e);
  const draft = draftOf(e);
  const reply = noteReplyOf(e);
  const parts = [e.message.text, e.project, workspace, kind, e.source, e.channel];
  for (const file of e.message.files) parts.push(file.name);
  for (const question of e.questions) parts.push(question.message);
  function takeAnswer(answer: HistoryAnswer) {
    parts.push(...answer.selectedOptions);
    if (answer.userInput) parts.push(answer.userInput);
    for (const path of answer.images) parts.push(fileName(path));
    for (const path of answer.files) parts.push(fileName(path));
  }
  for (const answer of e.answers) takeAnswer(answer);
  if (reply) {
    parts.push(reply.text);
    for (const file of reply.attachments) parts.push(file.name);
    for (const note of reply.annotations) parts.push(note.note);
  }
  if (draft) {
    for (const answer of draft.answers) takeAnswer(answer);
    for (const note of draft.annotations ?? []) parts.push(note.note);
  }
  if (ref.type === "agent") parts.push(ref.sessionId, ref.agentKind);
  if (ref.type === "mcp") parts.push(ref.instanceId, ref.project, "mcp");
  if (e.remote) parts.push(e.remote.hostName, e.remote.by ?? "");
  return {
    entry: e, workspace, kind, token, draft, facts,
    attachmentCount: attachmentCountOf(facts, "all"),
    summary: summaryOf(e),
    recorded: e.sessionTitle?.trim() ?? "",
    body: parts.join("\n").toLowerCase(),
  } as const;
}

export type HistoryRow = ReturnType<typeof historyRow>;

export function buildHistoryRows(entries: readonly HistoryEntry[], previous?: ReadonlyMap<string, HistoryRow>) {
  return new Map(entries.map(entry => {
    const row = previous?.get(entry.id);
    return [entry.id, row?.entry === entry ? row : historyRow(entry)];
  }));
}

/** Resolve each distinct label once per language, even if all entries came through the same channel. */
export function indexLabels(rows: ReadonlyMap<string, HistoryRow>, t: Composer["t"]) {
  const translations = new Map<string, string>();
  function label(key: string, fallback?: string) {
    let text = translations.get(key);
    if (text === undefined) {
      text = t(key);
      if (text === key && fallback !== undefined) text = fallback;
      translations.set(key, text);
    }
    return text;
  }
  const labels = new Map<string, string>();
  for (const { entry: e, kind, draft } of rows.values()) {
    const parts = [label(`history.channel.${e.channel}`, label("history.channel.unknown"))];
    if (kind) parts.push(label(`agents.kind.${kind}`, kind));
    if (e.async) {
      parts.push(label("history.note"));
      if (e.awayReport) parts.push(label("popup.note.awayCardTag"));
      if (e.noteReply) parts.push(label(`history.noteRoute.${e.noteReply.delivery}`));
    }
    if (draft) parts.push(label("history.draft"));
    if (e.remote) parts.push(label(`history.remote.outcome.${e.remote.outcome}`));
    labels.set(e.id, parts.join("\n").toLowerCase());
  }
  return labels;
}

export function highlightPattern(keywords: readonly string[]): RegExp | null {
  if (!keywords.length) return null;
  const pattern = [...keywords].sort((a, b) => b.length - a.length)
    .map(word => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|");
  return new RegExp(pattern, "gi");
}

function escapeHtml(value: string): string {
  return value.replace(/[&<>"]/g, char => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[char]!);
}

/** Match the original text so a search for "amp" never opens up an HTML entity. */
export function highlightText(value: string, pattern: RegExp | null): string {
  if (!pattern) return escapeHtml(value);
  let html = "";
  let end = 0;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(value))) {
    html += escapeHtml(value.slice(end, match.index)) + "<mark>" + escapeHtml(match[0]) + "</mark>";
    end = pattern.lastIndex;
  }
  return html + escapeHtml(value.slice(end));
}

const shortDates = new Map<string, Intl.DateTimeFormat>();

export function dateFormatter(locale: string) {
  let formatter = shortDates.get(locale);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat(locale, { dateStyle: "short" });
    shortDates.set(locale, formatter);
  }
  return formatter;
}

export function relativeTime(ms: number, formatter: Intl.DateTimeFormat, t: Composer["t"]): string {
  const now = Date.now();
  const min = Math.floor((now - ms) / 60000);
  if (min < 1) return t("history.time.justNow");
  if (min < 60) return t("history.time.minutesAgo", { n: min });
  const hr = Math.floor(min / 60);
  if (hr < 24) return t("history.time.hoursAgo", { n: hr });
  const date = new Date(ms);
  if (date.toDateString() === new Date(now - 86400000).toDateString()) return t("history.time.yesterday");
  return formatter.format(date);
}
