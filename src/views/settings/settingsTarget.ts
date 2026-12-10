// The address of a place in the settings window: `place`, `place#elementId` or `place#elementId#action`.
// The place is a page (`remote`) or one of its sub-pages (`remote/ios`); the five tab names of the
// earlier settings window (general, integration, channel, advanced, experimental) are still understood
// (nav.ts maps them). It is the argument of `open_settings`, the payload of the `settings-goto-tab` event
// and the initial `?tab=` of a new window. The place is switched to and the element scrolled to and
// highlighted (docs/specs/gui-agent-task-launch.md G5); the action is something the element's owner does
// once the jump has brought it on screen (docs/specs/setup-ios-guidance.md D7).

export interface SettingsTarget {
  /** Not checked here: nav.ts knows which places exist. */
  place: string;
  /** Empty when the address only names a place. */
  element: string;
  /** Empty when the address only points at the element. */
  action: string;
}

export function parseSettingsTarget(raw: string): SettingsTarget {
  const [place = "", element = "", action = ""] = raw.split("#");
  return { place, element, action };
}
