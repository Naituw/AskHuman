import type { OptionItem, PopupSubmission } from "../../lib/types";

export interface DiscardSummary {
  noteReplies: number;
  answers: number;
  annotations: number;
  images: number;
  files: number;
  selectedTodos: number;
  armedDirectives: number;
}

const emptySummary: DiscardSummary = {
  noteReplies: 0, answers: 0, annotations: 0, images: 0, files: 0, selectedTodos: 0, armedDirectives: 0,
};

export const discardCategories = Object.keys(emptySummary) as (keyof DiscardSummary)[];

export function totalDiscard(summaries: readonly Readonly<DiscardSummary>[]): DiscardSummary {
  const total = { ...emptySummary };
  for (const summary of summaries) for (const category of discardCategories) total[category] += summary[category];
  return total;
}

export function discardedSelections(questions: readonly { predefinedOptions: readonly OptionItem[] }[],
  text: readonly string[], chosen: readonly (readonly string[])[], todoIds: readonly string[]) {
  const selectedTodos = new Set(todoIds);
  let answers = 0;
  for (const [index, question] of questions.entries()) {
    let answered = !!text[index]?.trim();
    for (const option of question.predefinedOptions) {
      if (!chosen[index]?.includes(option.text)) continue;
      if (option.todoId) selectedTodos.add(option.todoId);
      else answered = true;
    }
    if (answered) answers++;
  }
  return { answers, selectedTodos: selectedTodos.size };
}

type CancelTarget = { id: string; acknowledgement: PopupSubmission } | { id: string; acknowledgement?: never };
export type PageCancelTarget = CancelTarget & { summary: Readonly<DiscardSummary> };

export async function cancelMembers(targets: readonly CancelTarget[], pending: (id: string) => boolean,
  acknowledge: (submission: PopupSubmission, id: string) => Promise<void>, cancel: (id: string) => Promise<void>) {
  const awaiting: string[] = [];
  const failures = new Map<string, string>();
  for (const { id, acknowledgement } of targets) {
    if (!pending(id)) continue;
    try {
      if (acknowledgement) await acknowledge(acknowledgement, id);
      else await cancel(id);
      awaiting.push(id);
    } catch (error) {
      if (!pending(id)) continue;
      const message = String(error);
      if (message.includes("no longer pending")) awaiting.push(id);
      else failures.set(id, message);
    }
  }
  return { awaiting, failures };
}
