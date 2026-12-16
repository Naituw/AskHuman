// What a window remembers of how it was left, kept in the webview's local storage like the other window
// preferences (`askhuman.*` keys). Storage may be unavailable or hold something unreadable; both mean that
// nothing is remembered, never an error.

/** Reads the JSON value stored under `key`, or `null` when there is none or it cannot be read. */
export function readViewMemory(key: string): unknown {
  try {
    const raw = localStorage.getItem(key);
    return raw === null ? null : JSON.parse(raw);
  } catch {
    return null;
  }
}

/** Stores `value` under `key`. A storage that refuses the write loses the memory and nothing else. */
export function writeViewMemory(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    /* The memory is a convenience; the window works without it. */
  }
}
