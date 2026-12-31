import { flushPromises, mount } from "@vue/test-utils";
import { reactive, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../../i18n";
import PopupPage from "./PopupPage.vue";

const useSettingsContext = vi.hoisted(() => vi.fn());
const openTestPopup = vi.hoisted(() => vi.fn());
const openInbox = vi.hoisted(() => vi.fn());

vi.mock("../context", () => ({ useSettingsContext }));
vi.mock("../../../lib/ipc", () => ({ openInbox, openTestPopup }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => ({ supported: false })) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("../../../lib/platform", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../lib/platform")>();
  return {
    ...actual,
    isMac: true,
    desktopPlatform: "mac",
    primaryModifierLabel: () => "⌘",
    primaryShortcutLabel: () => "⌘↵",
  };
});

type Sound = { kind: "none" } | { kind: "default" } | { kind: "named"; names: string[] };

describe("PopupPage", () => {
  const persist = vi.fn(async () => {});
  const unsetPath = vi.fn(async () => {});
  const flushSettings = vi.fn(async () => true);
  const actions = {
    stepWidth: vi.fn(),
    stepHeight: vi.fn(),
    changeSubmitKey: vi.fn(),
    changeWindowEffect: vi.fn(),
    changeAnimation: vi.fn(),
    changePopupSound: vi.fn(),
    previewSound: vi.fn(),
    changeSpeechLanguage: vi.fn(),
    startRecordShortcut: vi.fn(),
    clearShortcut: vi.fn(),
  };

  function setup(
    opts: {
      windowMode?: "merged" | "independent";
      enabled?: boolean;
      newWindowDesign?: boolean;
      embedded?: boolean;
      mac?: boolean;
      sound?: Sound;
      glass?: boolean;
      width?: number;
      height?: number;
      shortcut?: string;
    } = {},
  ) {
    const config = ref(
      reactive({
        general: {
          newWindowDesign: opts.newWindowDesign ?? true,
          alwaysOnTop: true,
          popupSubmitKey: "cmdEnter",
          appearAnimation: "alert",
          popupPrewarm: true,
          popupSound: "default",
          speechLanguage: "auto",
          speechShortcut: opts.shortcut ?? "cmd+d",
        },
        channels: {
          popup: {
            enabled: opts.enabled ?? true,
            ...(opts.windowMode !== undefined ? { windowMode: opts.windowMode } : {}),
            width: opts.width ?? 560,
            height: opts.height ?? 620,
            rememberSize: true,
          },
        },
        experimental: {
          enabled: false,
          verticalQuestions: false,
          inboxMiniStyle: "card",
          inboxRaiseOnAsk: false,
          inboxSystemNotifications: true,
        },
      }),
    );
    useSettingsContext.mockReturnValue({
      config,
      embedded: opts.embedded ?? false,
      isMac: opts.mac ?? true,
      persist,
      unsetPath,
      flushSettings,
      ...actions,
      glassSupported: ref(opts.glass ?? false),
      effectiveWindowEffect: ref("blur"),
      soundSupport: ref(opts.sound ?? { kind: "default" }),
      SPEECH_LANGUAGES: [
        { value: "auto", label: "Auto" },
        { value: "en-US", label: "English (US)" },
      ],
      recordingShortcut: ref(false),
      shortcutPreview: ref(""),
      shortcutError: ref(null),
    });
    const wrapper = mount(PopupPage, {
      global: { plugins: [i18n], stubs: { QuickRepliesCard: true } },
    });
    return { config, wrapper };
  }

  type Wrapper = ReturnType<typeof setup>["wrapper"];
  const groupTitles = (wrapper: Wrapper) => wrapper.findAll(".sx-group-title h2").map((h) => h.text());
  const segTexts = (wrapper: Wrapper, selector: string) => wrapper.findAll(`${selector} .seg`).map((b) => b.text());

  beforeEach(() => {
    i18n.global.locale.value = "en";
    persist.mockClear();
    unsetPath.mockClear();
    flushSettings.mockClear();
    openTestPopup.mockReset();
    openInbox.mockReset();
    for (const fn of Object.values(actions)) fn.mockReset();
  });

  describe("the page", () => {
    it("gathers everything about the question window, quick replies included", () => {
      const { wrapper } = setup();
      expect(wrapper.get("h1").text()).toBe("Question window");
      expect(groupTitles(wrapper)).toEqual([
        "Window design",
        "Window behavior",
        "Look and sound",
        "Default size",
        "Voice input",
      ]);
      expect(wrapper.find("quick-replies-card-stub").exists()).toBe(true);
    });

    it("offers a test window from its head", async () => {
      const { wrapper } = setup();
      const button = wrapper.get('[data-testid="popup-test"]');
      expect(button.text()).toBe("Open test window");
      await button.trigger("click");
      expect(openTestPopup).toHaveBeenCalledTimes(1);
    });

    it("disables previews when local delivery is off", async () => {
      const { wrapper } = setup({ enabled: false });
      const button = wrapper.get('[data-testid="popup-test"]');
      expect(button.attributes("disabled")).toBeDefined();
      expect(button.attributes("title")).toContain("Enable local questions");
      await button.trigger("click");
      expect(openTestPopup).not.toHaveBeenCalled();
    });

    it("leaves out what only exists on a Mac, and the sound when the system has none", () => {
      const { wrapper } = setup({ mac: false, sound: { kind: "none" } });
      expect(groupTitles(wrapper)).toEqual(["Window design", "Window behavior", "Default size"]);
      expect(wrapper.find("#window-effect").exists()).toBe(false);
      expect(wrapper.find("#speech").exists()).toBe(false);
    });
  });

  describe("window design", () => {
    it("waits for the new design to be saved before opening AskHuman", async () => {
      const { wrapper } = setup({ newWindowDesign: false });
      let finish!: (saved: boolean) => void;
      flushSettings.mockImplementationOnce(() => new Promise<boolean>(resolve => { finish = resolve; }));
      await wrapper.get("[data-testid=persistent-inbox]").setValue(true);
      const open = wrapper.get("#persistent-inbox .btn");
      await open.trigger("click");
      expect(flushSettings).toHaveBeenCalledOnce();
      expect(openInbox).not.toHaveBeenCalled();
      finish(true);
      await flushPromises();
      expect(openInbox).toHaveBeenCalledOnce();

      flushSettings.mockResolvedValueOnce(false);
      await open.trigger("click");
      expect(openInbox).toHaveBeenCalledOnce();
    });

    it("opens AskHuman from standalone Settings with Labs off, and keeps Classic controls separate", async () => {
      const { wrapper, config } = setup();
      const toggle = wrapper.get("#popup-design #persistent-inbox [data-testid=persistent-inbox]");
      expect(wrapper.find("#popup-behavior #persistent-inbox").exists()).toBe(false);
      expect(toggle.attributes("aria-label")).toBe("Use new window design");
      expect((toggle.element as HTMLInputElement).checked).toBe(true);
      expect(wrapper.find(".inbox-option").exists()).toBe(true);
      expect(wrapper.find("#always-on-top").exists()).toBe(false);
      expect(wrapper.find("#appear-animation").exists()).toBe(false);
      const open = wrapper.get("#persistent-inbox .btn");
      expect(open.text()).toBe("Open AskHuman");
      await open.trigger("click");
      expect(openInbox).toHaveBeenCalledOnce();

      await toggle.setValue(false);
      expect(config.value.general.newWindowDesign).toBe(false);
      expect(config.value.general.alwaysOnTop).toBe(true);
      expect(wrapper.find("#persistent-inbox .btn").exists()).toBe(false);
      expect(wrapper.find(".inbox-option").exists()).toBe(false);
      expect(wrapper.find("#always-on-top").exists()).toBe(true);
      expect(wrapper.find("#appear-animation").exists()).toBe(true);
      expect(persist).toHaveBeenCalledOnce();
    });

    it("omits the open action inside AskHuman", () => {
      const { wrapper } = setup({ embedded: true });
      expect(wrapper.find("#persistent-inbox .btn").exists()).toBe(false);
      expect(wrapper.find("[data-testid=persistent-inbox]").exists()).toBe(true);
    });

    it.each([
      ["en", "Use new window design", ["List", "Card", "Pill"]],
      ["zh", "使用新窗口设计", ["会话列表", "消息卡片", "单行胶囊"]],
    ] as const)("remembers the reminder style and raise preference across mode switches in %s", async (locale, label, styles) => {
      i18n.global.locale.value = locale;
      const { wrapper, config } = setup({ newWindowDesign: false });
      const toggle = wrapper.get("[data-testid=persistent-inbox]");
      expect(toggle.attributes("aria-label")).toBe(label);
      expect(wrapper.find(".inbox-option").exists()).toBe(false);
      await toggle.setValue(true);
      const buttons = wrapper.findAll(".inbox-option button.seg");
      expect(buttons.map(button => button.text())).toEqual(styles);
      expect(buttons.map(button => button.attributes("aria-pressed"))).toEqual(["false", "true", "false"]);
      await buttons[2].trigger("click");
      expect(persist).toHaveBeenCalledTimes(2);
      await wrapper.get("[data-testid=inbox-raise-on-ask]").setValue(true);
      expect(persist).toHaveBeenCalledTimes(3);
      await toggle.setValue(false);
      expect(wrapper.find(".inbox-option").exists()).toBe(false);
      await toggle.setValue(true);
      expect(config.value.experimental.inboxRaiseOnAsk).toBe(true);
      expect(config.value.experimental.inboxMiniStyle).toBe("line");
      expect(wrapper.get(".inbox-option .active").text()).toBe(styles[2]);
    });

    it("keeps appear animation exclusive to macOS in Classic mode", () => {
      const { wrapper } = setup({ mac: false, newWindowDesign: false });
      expect(wrapper.find("#always-on-top").exists()).toBe(true);
      expect(wrapper.find("#appear-animation").exists()).toBe(false);
    });
  });

  describe("turning the window off", () => {
    it("keeps the answer pane size and Open AskHuman available with local delivery off", () => {
      const { wrapper } = setup({ enabled: false });
      expect(wrapper.get("#popup-size .sx-info").attributes("data-tip")).toContain("excluding the sidebar");
      expect(wrapper.find("#persistent-inbox .btn").exists()).toBe(true);
    });

    it("explains remote delivery and hides the size in Classic mode", async () => {
      const { config, wrapper } = setup({ newWindowDesign: false });
      expect(wrapper.find("#popup-size").exists()).toBe(true);
      expect(wrapper.find("#popup-enable .sx-group-footer").exists()).toBe(false);

      await wrapper.get('[data-testid="popup-enabled"]').setValue(false);
      expect(config.value.channels.popup.enabled).toBe(false);
      expect(persist).toHaveBeenCalledTimes(1);
      expect(wrapper.find("#popup-size").exists()).toBe(false);
      expect(wrapper.get("#popup-enable .sx-group-footer").text()).toContain("questions are only sent to the remote channels that are enabled");
    });

    it("has no line under the switch in either state: the switch and what follows from turning it off say it", async () => {
      const { wrapper } = setup({ enabled: false });
      expect(wrapper.get("#popup-enable").find(".sx-row-sub").exists()).toBe(false);
      await wrapper.get('[data-testid="popup-enabled"]').setValue(true);
      expect(wrapper.get("#popup-enable").find(".sx-row-sub").exists()).toBe(false);
    });
  });

  describe("how it behaves", () => {
    it("saves the switches it owns", async () => {
      const { config, wrapper } = setup({ newWindowDesign: false });
      await wrapper.get("#always-on-top input").setValue(false);
      expect(config.value.general.alwaysOnTop).toBe(false);
      await wrapper.get("#prewarm input").setValue(false);
      expect(config.value.general.popupPrewarm).toBe(false);
      await wrapper.get("#vertical-questions input").setValue(true);
      expect(config.value.experimental.verticalQuestions).toBe(true);
      expect(persist).toHaveBeenCalledTimes(3);
    });

    it("keeps what the vertical-questions switch does behind an \"i\", with no line under its name", () => {
      const { wrapper } = setup();
      const row = wrapper.get("#vertical-questions");
      expect(row.find(".sx-row-sub").exists()).toBe(false);
      expect(row.get(".sx-row-label .sx-info").attributes("data-tip")).toBe(
        i18n.global.t("settings.experimental.verticalQuestionsDesc"),
      );
    });

    it("hands a changed submit shortcut to its handler, and says what the chosen one does behind an \"i\"", async () => {
      const { wrapper } = setup();
      expect(segTexts(wrapper, "#submit-key")).toEqual(["⌘↵ submit", "↵ submit"]);
      expect(wrapper.get("#submit-key").find(".sx-row-sub").exists()).toBe(false);
      expect(wrapper.get("#submit-key .sx-info").attributes("data-tip")).toContain("⌘↵ submits; Enter inserts a newline");
      await wrapper.findAll("#submit-key .seg")[1].trigger("click");
      expect(actions.changeSubmitKey).toHaveBeenCalledWith("enter");
    });
  });

  describe("how it looks and sounds", () => {
    it("offers the glass material only where it exists", () => {
      expect(segTexts(setup().wrapper, "#window-effect")).toHaveLength(2);
      expect(segTexts(setup({ glass: true }).wrapper, "#window-effect")).toHaveLength(3);
    });

    it("hands a chosen material and animation to their handlers", async () => {
      const { wrapper } = setup({ newWindowDesign: false });
      await wrapper.findAll("#window-effect .seg")[0].trigger("click");
      expect(actions.changeWindowEffect).toHaveBeenCalledWith("solid");
      expect(segTexts(wrapper, "#appear-animation")).toEqual(["None", "Standard", "Prominent"]);
      await wrapper.findAll("#appear-animation .seg")[0].trigger("click");
      expect(actions.changeAnimation).toHaveBeenCalledWith("none");
    });

    it("lists the system sounds by name when the platform has them, and previews the chosen one", async () => {
      const { wrapper } = setup({ sound: { kind: "named", names: ["Glass", "Ping"] } });
      expect(wrapper.get("#sound .sx-info").attributes("data-tip")).toContain("macOS notification settings");
      const options = wrapper.findAll("#sound option").map((o) => o.text());
      expect(options).toEqual(["Off", "Glass", "Ping"]);
      await wrapper.get("#sound select").setValue("Ping");
      expect(actions.changePopupSound).toHaveBeenCalledWith("Ping");
      await wrapper.get("#sound .btn").trigger("click");
      expect(actions.previewSound).toHaveBeenCalledTimes(1);
    });

    it("has a plain on/off sound where the platform has only one", () => {
      const { wrapper } = setup({ sound: { kind: "default" } });
      expect(wrapper.findAll("#sound option").map((o) => o.text())).toHaveLength(2);
    });
  });

  describe("how big it opens", () => {
    it("steps the width and height, and stops at the ends", async () => {
      const { wrapper } = setup({ width: 420, height: 500 });
      const [lessWide, wider, lessTall, taller] = wrapper.findAll("#popup-size .stepper button");
      expect(lessWide.attributes("disabled")).toBeDefined();
      expect(wider.attributes("disabled")).toBeUndefined();
      await wider.trigger("click");
      expect(actions.stepWidth).toHaveBeenCalledWith(20);
      await lessTall.trigger("click");
      expect(actions.stepHeight).toHaveBeenCalledWith(-20);
      await taller.trigger("click");
      expect(actions.stepHeight).toHaveBeenCalledWith(20);
    });

    it("displays the minimum size for older dimensions below the floor", () => {
      const { wrapper } = setup({ width: 360, height: 360 });
      expect(wrapper.findAll("#popup-size .stepper .val").map(value => value.text())).toEqual(["420", "480"]);
    });

    it("disables the decrease buttons at 420 by 480", () => {
      const { wrapper } = setup({ width: 420, height: 480 });
      const buttons = wrapper.findAll("#popup-size .stepper button");
      expect(buttons.map(button => button.attributes("disabled") !== undefined)).toEqual([true, false, true, false]);
    });

    it("saves whether to remember the size the person gave it", async () => {
      const { config, wrapper } = setup();
      await wrapper.get("#popup-size input").setValue(false);
      expect(config.value.channels.popup.rememberSize).toBe(false);
      expect(persist).toHaveBeenCalledTimes(1);
    });
  });

  describe("voice input", () => {
    it("shows the shortcut and starts recording a new one on a click", async () => {
      const { wrapper } = setup();
      const record = wrapper.get("#speech-shortcut .shortcut-rec");
      expect(record.text()).toContain("D");
      await record.trigger("click");
      expect(actions.startRecordShortcut).toHaveBeenCalledTimes(1);
    });

    it("can clear the shortcut only while there is one", async () => {
      const { wrapper } = setup();
      const last = (buttons: ReturnType<typeof wrapper.findAll>) => buttons[buttons.length - 1];
      const clear = () => last(wrapper.findAll("#speech-shortcut .btn"));
      expect(clear().attributes("disabled")).toBeUndefined();
      await clear().trigger("click");
      expect(actions.clearShortcut).toHaveBeenCalledTimes(1);

      const { wrapper: bare } = setup({ shortcut: "" });
      expect(last(bare.findAll("#speech-shortcut .btn")).attributes("disabled")).toBeDefined();
    });

    it("hands the recognition language to its handler", async () => {
      const { wrapper } = setup();
      await wrapper.get("#speech-language select").setValue("en-US");
      expect(actions.changeSpeechLanguage).toHaveBeenCalledWith("en-US");
    });
  });

  describe("the retired independent window mode", () => {
    it("hides the migration notice for absent or merged configs", () => {
      for (const mode of [undefined, "merged"] as const) {
        const { wrapper } = setup({ windowMode: mode });
        expect(wrapper.find('[data-testid="window-mode-retired-notice"]').exists()).toBe(false);
        expect(wrapper.text()).not.toContain("Question window mode");
        wrapper.unmount();
      }
    });

    it.each([
      ["en", "Independent window mode has been retired", "Got it"],
      ["zh", "独立窗口模式已停用", "知道了"],
    ] as const)(
      "shows a one-time notice for legacy independent configs and clears it on dismiss in %s",
      async (locale, snippet, buttonText) => {
        i18n.global.locale.value = locale;
        const { config, wrapper } = setup({ windowMode: "independent" });

        const notice = wrapper.find('[data-testid="window-mode-retired-notice"]');
        expect(notice.exists()).toBe(true);
        expect(notice.text()).toContain(snippet);

        const dismiss = wrapper.get('[data-testid="window-mode-retired-dismiss"]');
        expect(dismiss.text()).toBe(buttonText);

        await dismiss.trigger("click");
        expect(config.value.channels.popup.windowMode).toBe("merged");
        expect(unsetPath).toHaveBeenCalledWith("channels.popup.windowMode");
        expect(persist).not.toHaveBeenCalled();
        expect(wrapper.find('[data-testid="window-mode-retired-notice"]').exists()).toBe(false);
        wrapper.unmount();
      },
    );
  });

  it("speaks Chinese when the interface is Chinese", () => {
    i18n.global.locale.value = "zh";
    const { wrapper } = setup();
    expect(wrapper.get("h1").text()).toBe("提问窗口");
    expect(groupTitles(wrapper)).toContain("窗口行为");
    expect(wrapper.get('[data-testid="popup-test"]').text()).toBe("弹出测试窗口");
  });
});
