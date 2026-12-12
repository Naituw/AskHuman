// @vitest-environment node
import { describe, expect, it } from "vitest";
import { parseSettingsTarget } from "./settingsTarget";

describe("parseSettingsTarget", () => {
  it.each([
    ["channel", { place: "channel", element: "", action: "" }],
    ["remote/ios", { place: "remote/ios", element: "", action: "" }],
    ["integration#lifecycle-claude", { place: "integration", element: "lifecycle-claude", action: "" }],
    ["remote/ios#channel-ios#start", { place: "remote/ios", element: "channel-ios", action: "start" }],
    ["channel#channel-ios#", { place: "channel", element: "channel-ios", action: "" }],
    ["channel##start", { place: "channel", element: "", action: "start" }],
    ["", { place: "", element: "", action: "" }],
  ])("reads %j as place, element and action", (raw, expected) => {
    expect(parseSettingsTarget(raw)).toEqual(expected);
  });

  it("leaves the place for the caller to check", () => {
    expect(parseSettingsTarget("nowhere#x").place).toBe("nowhere");
  });
});
