// Shapes the sidebar components share.

/** A Mac in the sidebar's filter menu. */
export interface MacOption {
  id: string;
  label: string;
  icon?: string | null;
  /** Sessions of this Mac, whatever the state filter says. */
  count: number;
  status: "online" | "paused" | "offline" | "disconnected";
  /** Whether the Mac answers (a Mac that is off cannot take a task); absent means it does. */
  online?: boolean;
}
