// A prototype page also runs inside the app's HTML sandbox, as a page attached to a question: a document with an opaque
// origin, where the browser refuses localStorage. The page then keeps what it remembers in memory (until it is reloaded).
// A page imports this first, so that the storage is in place before any module reads it.
function memoryStorage(): Storage {
  const items = new Map<string, string>();
  return {
    get length() {
      return items.size;
    },
    key: (index) => Array.from(items.keys())[index] ?? null,
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => {
      items.set(key, String(value));
    },
    removeItem: (key) => {
      items.delete(key);
    },
    clear: () => items.clear(),
  };
}

try {
  void window.localStorage.length;
} catch {
  Object.defineProperty(window, "localStorage", { value: memoryStorage(), configurable: true });
}
