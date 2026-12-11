// Helpers over the title history of one session (docs/specs/session-title-sync.md §6): the stretches of time in which
// each of its titles was in force, as `session_title_timeline` and `resolve_history_title_timelines` return them.

import type { SessionTitlePeriod, SessionTitleSource } from "./types";

/** The stretch whose title was in force at `ms`: none before the first recorded title. `periods` run oldest first. */
export function periodAt(
  periods: readonly SessionTitlePeriod[] | undefined,
  ms: number,
): SessionTitlePeriod | undefined {
  if (!periods) return undefined;
  for (let index = periods.length - 1; index >= 0; index--) {
    const period = periods[index];
    if (ms >= period.fromMs) return period.toMs === null || ms < period.toMs ? period : undefined;
  }
  return undefined;
}

/** The title in force now: the last stretch's. */
export function currentTitleOf(periods: readonly SessionTitlePeriod[] | undefined): string {
  return periods?.length ? periods[periods.length - 1].title : "";
}

/** One title compared with another the way the history compares them: ignoring case and runs of whitespace. */
export function sameTitle(a: string, b: string): boolean {
  const flat = (value: string) => value.replace(/\s+/g, " ").trim().toLowerCase();
  return flat(a) === flat(b);
}

/** The distinct titles the session had before the one in force, newest first. */
export function formerTitlesOf(periods: readonly SessionTitlePeriod[] | undefined): string[] {
  if (!periods || periods.length < 2) return [];
  const current = currentTitleOf(periods);
  const seen: string[] = [];
  for (let index = periods.length - 2; index >= 0; index--) {
    const title = periods[index].title;
    if (!sameTitle(title, current) && !seen.some((other) => sameTitle(other, title))) seen.push(title);
  }
  return seen;
}

/** `MM-DD HH:mm` in the local time zone, with the year in front when it is not this year. */
export function formatStamp(ms: number, now: number = Date.now()): string {
  const date = new Date(ms);
  const two = (value: number) => String(value).padStart(2, "0");
  const day = `${two(date.getMonth() + 1)}-${two(date.getDate())} ${two(date.getHours())}:${two(date.getMinutes())}`;
  return date.getFullYear() === new Date(now).getFullYear() ? day : `${date.getFullYear()}-${day}`;
}

/**
 * The words that say who gave a title, or nothing when that is not known: a title backfilled from the request history
 * was seen there, but nothing says who set it.
 */
export function sourceLabelKey(src: SessionTitleSource): string | null {
  switch (src) {
    case "agent":
      return "titleHistory.source.agent";
    case "manual":
      return "titleHistory.source.manual";
    case "auto":
      return "titleHistory.source.auto";
    default:
      return null;
  }
}
