// Windows and Linux have no spare title strip inside the page, so the Agent session title goes into the
// native window title instead (docs/specs/popup-session-info.md). macOS draws it inside the page and keeps
// its native title hidden, so nothing is reported there. The page only reports the session title; the Rust
// side (`app/popup_title.rs`) owns the final text.
import { watchEffect, type Ref } from "vue";
import { popupSetSessionTitle } from "../../lib/ipc";
import { isMac } from "../../lib/platform";

// All mounted pages share one native window, including while the active page changes.
let pending: { title: string | null } | undefined;
let reporting = false;

export function usePopupWindowTitle(sessionTitle: Readonly<Ref<string>>, active: Readonly<Ref<boolean>>): void {
  if (isMac) return;
  watchEffect(onCleanup => {
    if (!active.value) return;
    const update = { title: sessionTitle.value.trim() || null };
    pending = update;
    onCleanup(() => { if (pending === update) pending = undefined; });
    void report();
  });
}

async function report(): Promise<void> {
  if (reporting) return;
  reporting = true;
  while (pending) {
    const { title } = pending;
    pending = undefined;
    try {
      await popupSetSessionTitle(title);
    } catch {
      // A failed write must not block the next title.
    }
  }
  reporting = false;
}
