export interface SlashQuery {
  start: number;
  end: number;
  query: string;
}

export function extractSlashQuery(text: string, selectionStart: number, selectionEnd: number): SlashQuery | null {
  if (selectionStart !== selectionEnd) return null;

  let start = selectionStart;
  while (start > 0 && !/\s/.test(text[start - 1])) start--;
  if (start === selectionStart || text[start] !== "/") return null;

  return { start, end: selectionStart, query: text.slice(start + 1, selectionStart) };
}

export function removeSlashQuery(text: string, { start, end }: Pick<SlashQuery, "start" | "end">) {
  return { text: text.slice(0, start) + text.slice(end), caret: start };
}
