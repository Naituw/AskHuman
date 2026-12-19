import { flushPromises, mount } from "@vue/test-utils";
import { reactive, ref } from "vue";
import { beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import InboxOptions from "./InboxOptions.vue";

const invoke = vi.hoisted(() => vi.fn());
const listenHandlers = vi.hoisted(() => new Map<string, (e: { payload: unknown }) => void>());
const useSettingsContext = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, cb: (e: { payload: unknown }) => void) => {
    listenHandlers.set(name, cb);
    return () => {
      listenHandlers.delete(name);
    };
  }),
}));
vi.mock("./context", () => ({ useSettingsContext }));

const persist = vi.fn(async () => {});

function mountOptions(inboxSystemNotifications = true) {
  const config = ref({
    general: { newWindowDesign: true },
    experimental: reactive({
      enabled: false,
      inboxMiniStyle: "card",
      inboxRaiseOnAsk: false,
      inboxSystemNotifications,
    }),
  });
  useSettingsContext.mockReturnValue({ config, persist });
  return { config, wrapper: mount(InboxOptions, { global: { plugins: [i18n] } }) };
}

beforeEach(() => {
  invoke.mockReset();
  persist.mockClear();
  listenHandlers.clear();
  i18n.global.locale.value = "en";
});

it("hides the macOS notification toggle when unsupported", async () => {
  invoke.mockResolvedValueOnce({ supported: false, status: "unsupported" });
  const { wrapper } = mountOptions(true);
  await flushPromises();
  expect(wrapper.find("[data-testid=inbox-system-notifications]").exists()).toBe(false);
});

it("shows the toggle on macOS and requests permission when toggled on from notDetermined", async () => {
  invoke
    .mockResolvedValueOnce({ supported: true, status: "notDetermined" })
    .mockResolvedValueOnce({ supported: true, status: "authorized" });
  const { config, wrapper } = mountOptions(false);
  await flushPromises();

  const toggle = wrapper.get("[data-testid=inbox-system-notifications]");
  expect((toggle.element as HTMLInputElement).checked).toBe(false);
  await toggle.setValue(true);
  await flushPromises();

  expect(config.value.experimental.inboxSystemNotifications).toBe(true);
  expect(persist).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith("inbox_notification_request_permission");
});

it("offers an explicit Allow Notifications button when enabled and notDetermined", async () => {
  invoke
    .mockResolvedValueOnce({ supported: true, status: "notDetermined" })
    .mockResolvedValueOnce({ supported: true, status: "authorized" });
  const { wrapper } = mountOptions(true);
  await flushPromises();

  expect(wrapper.get(".sx-row-sub").text()).toContain("not been granted");
  const btn = wrapper.get("[data-testid=inbox-system-notifications-request-auth]");
  await btn.trigger("click");
  await flushPromises();

  expect(invoke).toHaveBeenCalledWith("inbox_notification_request_permission");
  expect(wrapper.find("[data-testid=inbox-system-notifications-request-auth]").exists()).toBe(false);
});

it("shows the System Settings button when denied and hides it once authorized", async () => {
  invoke.mockResolvedValueOnce({ supported: true, status: "denied" });
  const { wrapper } = mountOptions(true);
  await flushPromises();

  expect(wrapper.get(".sx-row-sub").text()).toContain("turned off in System Settings");
  const btn = wrapper.get("[data-testid=inbox-system-notifications-open-settings]");
  await btn.trigger("click");
  expect(invoke).toHaveBeenCalledWith("inbox_notification_open_settings");

  listenHandlers.get("inbox-notification-status")?.({ payload: "authorized" });
  await flushPromises();
  expect(wrapper.find("[data-testid=inbox-system-notifications-open-settings]").exists()).toBe(false);
});
