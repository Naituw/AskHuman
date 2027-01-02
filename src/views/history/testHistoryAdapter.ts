// The browser prototype and view tests share the desktop history wire format.
import { draftOf, noteReplyOf } from "../../lib/history";
import { attachmentFactsOf, NO_ATTACHMENTS } from "../../lib/historyAttachments";
import { previewLine } from "../../lib/previewLine";
import type {
  HistoryAnswer, HistoryEntry, HistoryEntryResponse, HistoryListEntry, HistoryListResponse,
  HistorySearchResponse, ProjectInfo,
} from "../../lib/types";
import { fileName } from "./historyRows";

function summaryOf(entry: HistoryEntry) {
  for (const text of [entry.message.text, ...entry.questions.map(q => q.message)]) {
    const summary = previewLine(text);
    if (summary) return summary;
  }
  return entry.async ? entry.message.files[0]?.name ?? "" : "";
}

function projectEntry(entry: HistoryEntry, summary: string): HistoryListEntry {
  const { id, timestampMs, project, source, agentKind, agentSessionId, sessionTitle, mcpInstanceId,
    channel, deviceName, platform, action, async, awayReport, remote } = entry;
  const draft = draftOf(entry);
  const facts = attachmentFactsOf(entry);
  const noteDelivery = noteReplyOf(entry)?.delivery;
  return {
    id, timestampMs, project, source, channel, action, summary,
    ...(agentKind != null ? { agentKind } : {}),
    ...(agentSessionId != null ? { agentSessionId } : {}),
    ...(sessionTitle != null ? { sessionTitle } : {}),
    ...(mcpInstanceId != null ? { mcpInstanceId } : {}),
    ...(deviceName != null ? { deviceName } : {}),
    ...(platform != null ? { platform } : {}),
    ...(async ? { async } : {}),
    ...(awayReport ? { awayReport } : {}),
    ...(noteDelivery ? { noteDelivery } : {}),
    ...(draft ? { draftClaimed: draft.claimedBy != null } : {}),
    ...(remote ? {
      remote: {
        hostId: remote.hostId,
        hostName: remote.hostName,
        ...(remote.hostIcon != null ? { hostIcon: remote.hostIcon } : {}),
        outcome: remote.outcome,
        ...(remote.by != null ? { by: remote.by } : {}),
      },
    } : {}),
    ...(facts === NO_ATTACHMENTS ? {} : {
      attachments: {
        question: facts.question, reply: facts.reply,
        questionExts: [...facts.questionExts], replyExts: [...facts.replyExts],
      },
    }),
  };
}

function bodyOf(entry: HistoryEntry) {
  const parts = [entry.message.text, ...entry.message.files.map(file => file.name), ...entry.questions.map(q => q.message)];
  function takeAnswers(answers: HistoryAnswer[]) {
    for (const answer of answers) {
      parts.push(...answer.selectedOptions);
      if (answer.userInput) parts.push(answer.userInput);
      parts.push(...answer.images.map(fileName), ...answer.files.map(fileName));
    }
  }
  takeAnswers(entry.answers);
  const reply = noteReplyOf(entry);
  if (reply) parts.push(reply.text, ...reply.attachments.map(file => file.name), ...reply.annotations.map(note => note.note));
  const draft = draftOf(entry);
  if (draft) {
    takeAnswers(draft.answers);
    for (const annotation of draft.annotations ?? []) parts.push(annotation.note);
  }
  return parts.join("\n").toLowerCase();
}

export function createHistoryAdapter(
  read: () => HistoryEntry[] | Promise<HistoryEntry[]>,
  projects: () => ProjectInfo[] = () => [],
  summary = summaryOf,
) {
  let generation = 0;
  let entries: HistoryEntry[] = [];
  let bodies: string[] | undefined;

  function search(words: string[]) {
    return words.map(raw => {
      const word = raw.trim().toLowerCase();
      if (!word) return [];
      bodies ??= entries.map(bodyOf);
      return bodies.flatMap((body, index) => body.includes(word) ? [index] : []);
    });
  }

  return {
    async historyList(words: string[] = []): Promise<HistoryListResponse> {
      entries = await read();
      bodies = undefined;
      return {
        revision: String(++generation), projects: projects(),
        entries: entries.map(entry => projectEntry(entry, summary(entry))),
        hitsByWord: search(words),
      };
    },
    async historySearch(revision: string, words: string[]): Promise<HistorySearchResponse> {
      const stale = revision !== String(generation);
      return { revision: String(generation), stale, hitsByWord: stale ? [] : search(words) };
    },
    async historyEntry(revision: string, id: string): Promise<HistoryEntryResponse> {
      const stale = revision !== String(generation);
      const entry = stale ? null : entries.find(entry => entry.id === id) ?? null;
      return { revision: String(generation), stale, entry };
    },
  };
}
