// The little texts a note group page puts around the notes themselves (docs/specs/agent-note-groups.md H4, H10): when a card
// came, and how a card is named in a list. Pure, so that the cases are tested rather than looked at.

/**
 * When a note came, as its card says it: only the hour and minute for a note of today, the date as well for any other day
 * (H4). The format follows the system, like every other absolute time in the popup. Nothing for a note without a time.
 */
export function noteCardTime(createdAtMs: number, now: number = Date.now(), locales?: string | string[]): string {
  if (!createdAtMs) return "";
  const then = new Date(createdAtMs);
  const clock: Intl.DateTimeFormatOptions = { hour: "2-digit", minute: "2-digit" };
  const sameDay = then.toDateString() === new Date(now).toDateString();
  return sameDay
    ? then.toLocaleTimeString(locales, clock)
    : then.toLocaleString(locales, { month: "numeric", day: "numeric", ...clock });
}

/** The opening of a note, to name its card in a list: its first line with something on it, shortened to `max` characters. */
export function noteExcerpt(text: string, max = 36): string {
  // Markdown marks that start a line (heading, quote, bullet) and code ticks are not part of what the note says.
  const line = text.split("\n").map(part => part.replace(/`/g, "").replace(/^[\s#>*+-]+/, "").trim()).find(part => part !== "") ?? "";
  const chars = Array.from(line);
  return chars.length > max ? `${chars.slice(0, max).join("")}…` : line;
}
