// "3m ago" style times for the todo window and the todo panel beside a message. The words are `todosWin.time.*`.

export type Translate = (key: string, named?: Record<string, unknown>) => string;

let fullDateTime: Intl.DateTimeFormat | undefined;
const shortDates = new Map<string, Intl.DateTimeFormat | null>();

/** The full date and time, for a tooltip. */
export function absoluteTimeLabel(ms: number): string {
  if (!ms) return "";
  // Match Date.toLocaleString()'s default date and time fields in the system locale.
  fullDateTime ??= new Intl.DateTimeFormat(undefined, {
    year: "numeric", month: "numeric", day: "numeric",
    hour: "numeric", minute: "numeric", second: "numeric",
  });
  return fullDateTime.format(ms);
}

/** How long ago `ms` was, in the largest unit that fits; a date once it is a week old. */
export function relativeTimeLabel(ms: number, t: Translate, locale: string, now = Date.now()): string {
  if (!ms) return "";
  const diff = Math.max(0, now - ms);
  const sec = Math.floor(diff / 1000);
  if (sec < 5) return t("todosWin.time.justNow");
  if (sec < 60) return t("todosWin.time.secondsAgo", { n: sec });
  const min = Math.floor(sec / 60);
  if (min < 60) return t("todosWin.time.minutesAgo", { n: min });
  const hr = Math.floor(min / 60);
  if (hr < 24) return t("todosWin.time.hoursAgo", { n: hr });
  const d = new Date(ms);
  const yd = new Date(now - 86400000);
  if (
    d.getFullYear() === yd.getFullYear() &&
    d.getMonth() === yd.getMonth() &&
    d.getDate() === yd.getDate()
  ) {
    return t("todosWin.time.yesterday");
  }
  const day = Math.floor(hr / 24);
  if (day < 7) return t("todosWin.time.daysAgo", { n: day });
  let formatter = shortDates.get(locale);
  if (formatter === undefined) {
    try {
      formatter = new Intl.DateTimeFormat(locale, {
        month: "numeric",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      });
    } catch {
      formatter = null;
    }
    shortDates.set(locale, formatter);
  }
  return formatter ? formatter.format(d) : absoluteTimeLabel(ms);
}
