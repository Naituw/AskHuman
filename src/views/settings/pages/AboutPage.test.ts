// The About page's update group does what a jump to `about#about-version#check` asks: a manual check, as
// a click on its "Check" button runs (the application menu's "Check for Updates…" opens exactly this address).
import { mount } from "@vue/test-utils";
import { ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { UpdateInfo } from "../../../lib/types";
import { i18n } from "../../../i18n";
import { actOnSettingsTarget } from "../targetAction";
import AboutPage from "./AboutPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());
vi.mock("../context", () => ({ useSettingsContext }));

const checkUpdate = vi.fn(async (_manual: boolean) => {});

function page(updateInfo: UpdateInfo | null = null) {
  useSettingsContext.mockReturnValue({
    appVersion: ref("1.0.0"),
    updateInfo: ref(updateInfo),
    updateChecking: ref(false),
    updateApplying: ref(false),
    updatePreparing: ref(false),
    updateDone: ref(false),
    manualCommandCopied: ref(false),
    updateError: ref(""),
    updateProgress: ref(0),
    notesHtml: ref(""),
    loadUpdateNotes: vi.fn(),
    currentNotesOpen: ref(false),
    currentNotesHtml: ref(""),
    currentNotesLoading: ref(false),
    currentNotesError: ref(""),
    toggleCurrentNotes: vi.fn(),
    checkUpdate,
    applyUpdate: vi.fn(),
    copyManualCommand: vi.fn(),
    prepareManualUpdate: vi.fn(),
    openReleases: vi.fn(),
    onNotesClick: vi.fn(),
    restartSettingsNow: vi.fn(),
  });
  return mount(AboutPage, {
    attachTo: document.body,
    global: { plugins: [i18n], stubs: { BrandBadge: true, RenderedMarkdown: true } },
  });
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  checkUpdate.mockClear();
  document.body.innerHTML = "";
});

describe("AboutPage settings actions", () => {
  it("runs a manual check when the jump to the update group ends in #check", () => {
    const w = page();
    actOnSettingsTarget(document.getElementById("about-version"), "check");
    expect(checkUpdate).toHaveBeenCalledTimes(1);
    expect(checkUpdate).toHaveBeenCalledWith(true);
    w.unmount();
  });

  it("does nothing for an action it does not know", () => {
    const w = page();
    actOnSettingsTarget(document.getElementById("about-version"), "start");
    expect(checkUpdate).not.toHaveBeenCalled();
    w.unmount();
  });

  it("checks by hand from its own button too", async () => {
    const w = page();
    await w.find("button.btn").trigger("click");
    expect(checkUpdate).toHaveBeenCalledWith(true);
    w.unmount();
  });

  it("shows externally-managed guidance without Windows manual-prepare controls", () => {
    const w = page({
      available: true,
      currentVersion: "0.21.2",
      latestVersion: "0.21.3",
      releaseNotes: "",
      sourceUrl: "https://github.com/Naituw/AskHuman/releases/tag/v0.21.3",
      isNpm: false,
      applyMode: "externallyManaged",
      manualCommand: "",
    });
    const text = w.text();
    expect(text).toContain(i18n.global.t("settings.about.externallyManagedHint"));
    expect(text).not.toContain(i18n.global.t("settings.about.manualUnavailable"));
    expect(text).not.toContain(i18n.global.t("settings.about.prepareManual"));
    expect(text).not.toContain(i18n.global.t("settings.about.prepareManualHint"));
    expect(w.find(".sx-callout-act").exists()).toBe(false);
    expect(text).toContain(i18n.global.t("settings.about.openReleasePage"));
    w.unmount();
  });
});
