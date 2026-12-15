// Why the mark or the title of a session of another Mac cannot be changed right now (docs/specs/session-marks.md §8). That
// Mac owns the session and applies the change, so it must be paired, online and run an AskHuman that takes the message.
import type { ConsoleHost } from "./desktopV7";

export type MarkBlock = "notPaired" | "offline" | "tooOld";

/** `null` when the Mac can be asked to change a mark or a title. */
export function markBlockOf(host: Pick<ConsoleHost, "online" | "caps"> | null | undefined): MarkBlock | null {
  if (!host) return "notPaired";
  if (!host.online) return "offline";
  return host.caps?.sessionMarks === true ? null : "tooOld";
}
