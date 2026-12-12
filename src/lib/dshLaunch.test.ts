import { expect, it } from "vitest";
import { dshLaunchDescription, dshLaunchReasons } from "./dshLaunch";
import { i18n } from "../i18n";
import type { DshLaunchStatus } from "./ipc";

const t = (key: string, values?: Record<string, string>) => i18n.global.t(key, values ?? {});

function status(patch: Partial<DshLaunchStatus>): DshLaunchStatus {
  return {
    preference: "desktop",
    target: "desktop",
    desktopAvailable: true,
    terminalAvailable: false,
    desktopReason: null,
    terminalReason: "cliNotDetected",
    integrated: true,
    hosts: [],
    ...patch,
  };
}

it("says a connected host is used, without a reason, when it is both preferred and available", () => {
  i18n.global.locale.value = "en";
  expect(dshLaunchDescription(status({}), t)).toBe("New tasks will use the connected DeepSeek Harness");
});

it("says why the host was passed over when dsh web is used instead", () => {
  i18n.global.locale.value = "en";
  expect(
    dshLaunchDescription(
      status({ target: "terminal", desktopAvailable: false, terminalAvailable: true, desktopReason: "noHost", terminalReason: null }),
      t,
    ),
  ).toBe(
    "New tasks will use dsh web in a terminal (no DeepSeek Harness is connected to AskHuman (open dsh web or the Desktop App first))",
  );
});

it("names both problems when neither route works, the preferred one leading", () => {
  i18n.global.locale.value = "en";
  const stuck = status({ target: null, desktopAvailable: false, desktopReason: "noHost", terminalReason: "cliNotDetected" });
  expect(dshLaunchDescription(stuck, t)).toBe(
    "Unable to start: no DeepSeek Harness is connected to AskHuman (open dsh web or the Desktop App first); the dsh command was not detected",
  );
  expect(dshLaunchDescription({ ...stuck, preference: "terminal" }, t)).toBe(
    "Unable to start: the dsh command was not detected; no DeepSeek Harness is connected to AskHuman (open dsh web or the Desktop App first)",
  );
});

it("lists each reason once and nothing when both routes work", () => {
  i18n.global.locale.value = "en";
  const same = status({ target: null, desktopAvailable: false, desktopReason: "integrationDisabled", terminalReason: "integrationDisabled" });
  expect(dshLaunchReasons(same, t)).toEqual(["DeepSeek Harness integration with AskHuman is disabled"]);
  expect(dshLaunchReasons(status({ terminalReason: null }), t)).toEqual([]);
});

it("has a Chinese sentence for every reason the backend can give", () => {
  i18n.global.locale.value = "zh";
  const reasons = [
    "integrationDisabled", "noHost", "hostCannotCreate", "cliNotDetected", "cliIntegrationNotConfigured",
    "cliTrackingDisabled", "cliTrackingNeedsUpdate", "cliTrackingNotConfigured", "unsupportedPlatform",
    "terminalUnavailable",
  ] as const;
  for (const reason of reasons) {
    const text = t(`dshHost.launch.reasons.${reason}`);
    expect(text, reason).not.toContain("dshHost.");
    expect(text, reason).toMatch(/[\u4e00-\u9fff]/);
  }
  expect(dshLaunchDescription(status({}), t)).toBe("新任务将使用已连接的 DeepSeek Harness");
});
