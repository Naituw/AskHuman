import { afterEach, describe, expect, it, vi } from "vitest";
import {
  actOnSettingsTarget,
  revealSettingsTarget,
  SETTINGS_ACTION_EVENT,
  SETTINGS_REVEAL_EVENT,
} from "./targetAction";

afterEach(() => {
  document.body.innerHTML = "";
});

function card() {
  const outer = document.createElement("section");
  const el = document.createElement("div");
  outer.appendChild(el);
  document.body.appendChild(outer);
  return { outer, el };
}

describe("actOnSettingsTarget", () => {
  it("announces the action on the target, where its owner (or an ancestor) can hear it", () => {
    const { outer, el } = card();
    const heard = vi.fn();
    outer.addEventListener(SETTINGS_ACTION_EVENT, (event) => heard((event as CustomEvent).detail));
    actOnSettingsTarget(el, "start");
    expect(heard).toHaveBeenCalledTimes(1);
    expect(heard).toHaveBeenCalledWith({ action: "start" });
  });

  it.each([
    ["has no action", (el: Element) => actOnSettingsTarget(el, "")],
    ["is not there", () => actOnSettingsTarget(null, "start")],
  ])("announces nothing when the target %s", (_name, act) => {
    const { outer, el } = card();
    const heard = vi.fn();
    outer.addEventListener(SETTINGS_ACTION_EVENT, heard);
    act(el);
    expect(heard).not.toHaveBeenCalled();
  });
});

describe("revealSettingsTarget", () => {
  it("asks, on the target, whatever folds it away to open, where an ancestor can hear it", () => {
    const { outer, el } = card();
    const heard = vi.fn();
    outer.addEventListener(SETTINGS_REVEAL_EVENT, heard);
    revealSettingsTarget(el);
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("asks nothing of an element that is not there", () => {
    const heard = vi.fn();
    document.addEventListener(SETTINGS_REVEAL_EVENT, heard);
    revealSettingsTarget(null);
    revealSettingsTarget(undefined);
    document.removeEventListener(SETTINGS_REVEAL_EVENT, heard);
    expect(heard).not.toHaveBeenCalled();
  });

  it("is a different call from the action of a jump", () => {
    const { outer, el } = card();
    const action = vi.fn();
    outer.addEventListener(SETTINGS_ACTION_EVENT, action);
    revealSettingsTarget(el);
    expect(action).not.toHaveBeenCalled();
  });
});
