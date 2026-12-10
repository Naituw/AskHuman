// A jump can ask for more than showing its target: `place#element#action` (see settingsTarget.ts)
// hands `action` to the owner of the element once the page is there. The jump announces the action
// on the target element with a bubbling event; whatever page or group knows the action does it on
// hearing the event at its root, anything else ignores it.

export const SETTINGS_ACTION_EVENT = "settings-action";

/** Tell the owner of `el` what the jump asked for besides showing it. */
export function actOnSettingsTarget(el: Element | null | undefined, action: string): void {
  if (!el || !action) return;
  el.dispatchEvent(new CustomEvent(SETTINGS_ACTION_EVENT, { bubbles: true, detail: { action } }));
}

// Before a jump scrolls to its target, the target announces itself with a bubbling event, so whatever
// folds it away (a group's advanced options) opens first and the scroll measures the target in place.

export const SETTINGS_REVEAL_EVENT = "settings-reveal";

/** Ask whatever folds `el` away to open. */
export function revealSettingsTarget(el: Element | null | undefined): void {
  el?.dispatchEvent(new CustomEvent(SETTINGS_REVEAL_EVENT, { bubbles: true }));
}
