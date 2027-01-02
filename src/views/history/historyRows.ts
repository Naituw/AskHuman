import type { Composer } from "vue-i18n";
import { agentKindOf, historyPartitionOf, workspaceNameOf } from "../../lib/history";
import { attachmentCountOf, attachmentFactsFromSummary } from "../../lib/historyAttachments";
import type { HistoryListEntry } from "../../lib/types";

export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() || path;
}

function historyRow(e: HistoryListEntry) {
  const facts = attachmentFactsFromSummary(e.attachments);
  const workspace = workspaceNameOf(e);
  const kind = agentKindOf(e);
  const { ref, token } = historyPartitionOf(e);
  const parts = [e.project, workspace, kind, e.source, e.channel];
  if (ref.type === "agent") parts.push(ref.sessionId, ref.agentKind);
  if (ref.type === "mcp") parts.push(ref.instanceId, ref.project, "mcp");
  if (e.remote) parts.push(e.remote.hostName, e.remote.by ?? "");
  return {
    entry: e, workspace, kind, token, facts,
    hasDraft: e.draftClaimed != null,
    draftClaimed: e.draftClaimed,
    attachmentCount: attachmentCountOf(facts, "all"),
    summary: e.summary,
    recorded: e.sessionTitle?.trim() ?? "",
    meta: parts.join("\n").toLowerCase(),
  } as const;
}

export type HistoryRow = ReturnType<typeof historyRow>;

export function buildHistoryRows(entries: readonly HistoryListEntry[], previous?: ReadonlyMap<string, HistoryRow>) {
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
  for (const { entry: e, kind } of rows.values()) {
    const parts = [label(`history.channel.${e.channel}`, label("history.channel.unknown"))];
    if (kind) parts.push(label(`agents.kind.${kind}`, kind));
    if (e.async) {
      parts.push(label("history.note"));
      if (e.awayReport) parts.push(label("popup.note.awayCardTag"));
      if (e.noteDelivery) parts.push(label(`history.noteRoute.${e.noteDelivery}`));
    }
    if (e.draftClaimed != null) parts.push(label("history.draft"));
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
