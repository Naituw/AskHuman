import { mount } from "@vue/test-utils";
import { reactive, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import GeneralTab from "./GeneralTab.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("./context", () => ({ useSettingsContext }));
vi.mock("../../lib/ipc", () => ({ openTestPopup: vi.fn() }));
vi.mock("../../lib/platform", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../lib/platform")>();
  return {
    ...actual,
    isMac: true,
    desktopPlatform: "mac",
    primaryModifierLabel: () => "⌘",
    primaryShortcutLabel: () => "⌘↵",
  };
});

describe("GeneralTab popup window mode soft sunset", () => {
  const persist = vi.fn(async () => {});

  function setup(windowMode?: "merged" | "independent") {
    const config = ref(
      reactive({
        general: {
          theme: "system",
          language: "auto",
          alwaysOnTop: true,
          popupSubmitKey: "cmdEnter",
          windowEffect: "blur",
          appearAnimation: "alert",
          popupPrewarm: true,
          popupSound: "default",
          popupVerticalQuestions: false,
          menuBarIcon: "always",
          historyLimit: 200,
          todoHistoryLimit: 200,
          speechLanguage: "auto",
          speechShortcut: "cmd+d",
          away: { capsule: true, welcomeBack: true, pushAfterSecs: 60 },
          quickReplies: null,
        },
        channels: {
          popup: {
            enabled: true,
            ...(windowMode !== undefined ? { windowMode } : {}),
            width: 560,
            height: 620,
            rememberSize: true,
            previewWidth: 700,
            sidebarWidth: 240,
          },
        },
        experimental: { enabled: false },
      }),
    );

    useSettingsContext.mockReturnValue({
      config,
      isMac: true,
      persist,
      changeTheme: vi.fn(),
      changeLanguage: vi.fn(),
      changeSubmitKey: vi.fn(),
      glassSupported: ref(false),
      effectiveWindowEffect: ref("blur"),
      changeWindowEffect: vi.fn(),
      changeAnimation: vi.fn(),
      soundSupport: ref({ supported: false, presets: [] }),
      changePopupSound: vi.fn(),
      previewSound: vi.fn(),
      changeMenuBarIcon: vi.fn(),
      changeHistoryLimit: vi.fn(),
      changeTodoHistoryLimit: vi.fn(),
      overLimit: ref(false),
      cleanHistoryNow: vi.fn(),
      SPEECH_LANGUAGES: [{ value: "auto", label: "Auto" }],
      changeSpeechLanguage: vi.fn(),
      recordingShortcut: ref(false),
      shortcutPreview: ref(""),
      shortcutError: ref(""),
      startRecordShortcut: vi.fn(),
      clearShortcut: vi.fn(),
      toggleExperimental: vi.fn(),
      appVersion: ref("0.18.3"),
      updateInfo: ref(null),
      updateChecking: ref(false),
      updateApplying: ref(false),
      updatePreparing: ref(false),
      updateDone: ref(false),
      manualCommandCopied: ref(false),
      updateError: ref(""),
      updateProgress: ref(0),
      notesHtml: ref(""),
      currentNotesOpen: ref(false),
      currentNotesHtml: ref(""),
      currentNotesLoading: ref(false),
      currentNotesError: ref(""),
      toggleCurrentNotes: vi.fn(),
      checkUpdate: vi.fn(),
      applyUpdate: vi.fn(),
      copyManualCommand: vi.fn(),
      prepareManualUpdate: vi.fn(),
      openReleases: vi.fn(),
      onNotesClick: vi.fn(),
      restartSettingsNow: vi.fn(),
    });

    const wrapper = mount(GeneralTab, {
      global: {
        plugins: [i18n],
        stubs: {
          SetupCard: true,
          AwayCard: true,
          QuickRepliesCard: true,
          LoginItemRow: true,
          RenderedMarkdown: true,
        },
      },
    });
    return { config, wrapper };
  }

  beforeEach(() => {
    i18n.global.locale.value = "en";
    persist.mockClear();
  });

  it("hides both the window-mode toggle and the migration notice for absent or merged configs", () => {
    for (const mode of [undefined, "merged"] as const) {
      const { wrapper } = setup(mode);
      expect(wrapper.find('[data-testid="window-mode-retired-notice"]').exists()).toBe(false);
      expect(wrapper.text()).not.toContain("Question window mode");
      wrapper.unmount();
    }
  });

  it.each([
    ["en", "Independent window mode has been retired", "Got it"],
    ["zh", "独立窗口模式已下线", "知道了"],
  ] as const)(
    "shows a one-time notice for legacy independent configs and clears it on dismiss in %s",
    async (locale, snippet, buttonText) => {
      i18n.global.locale.value = locale;
      const { config, wrapper } = setup("independent");

      const notice = wrapper.find('[data-testid="window-mode-retired-notice"]');
      expect(notice.exists()).toBe(true);
      expect(notice.text()).toContain(snippet);

      const dismiss = wrapper.get('[data-testid="window-mode-retired-dismiss"]');
      expect(dismiss.text()).toBe(buttonText);

      await dismiss.trigger("click");
      expect(config.value.channels.popup.windowMode).toBe("merged");
      expect(persist).toHaveBeenCalledTimes(1);
      expect(wrapper.find('[data-testid="window-mode-retired-notice"]').exists()).toBe(false);
      wrapper.unmount();
    },
  );
});
