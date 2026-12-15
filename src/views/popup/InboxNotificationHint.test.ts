import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import InboxNotificationHint from "./InboxNotificationHint.vue";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

const read = "inbox_notification_status";
const request = "inbox_notification_request_permission";
const settings = "inbox_notification_open_settings";
const result = (status: string) => ({ supported: true, status });
let view: VueWrapper;
async function open(active = true) {
  view = mount(InboxNotificationHint, { props: { active }, global: { plugins: [i18n] } });
  await flushPromises();
}
const click = async (selector = "button") => {
  await view.get(selector).trigger("click");
  await flushPromises();
};

beforeEach(() => {
  invoke.mockReset().mockResolvedValue(result("notDetermined"));
  i18n.global.locale.value = "en";
});
afterEach(() => {
  view.unmount();
  localStorage.removeItem("askhuman.inbox.notificationHintDismissed");
});

it("only asks after a click and drops the control when authorized", async () => {
  await open(false);
  expect(invoke).not.toHaveBeenCalled();
  await view.setProps({ active: true });
  await flushPromises();
  expect(invoke.mock.calls).toEqual([[read]]);
  expect(view.get("button").text()).toBe("Enable system notifications");
  invoke.mockResolvedValueOnce(result("authorized"));
  await click();
  expect(invoke).toHaveBeenCalledWith(request);
  expect(view.find("button").exists()).toBe(false);
  expect(view.text()).toBe("No requests waiting for you.");
});

it("rechecks a missed prompt and never requests twice while macOS is still waiting", async () => {
  await open();
  let finish!: (value: ReturnType<typeof result>) => void;
  invoke.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  await click();
  expect(view.get("button").text()).toBe("Missed the prompt?");
  await click();
  expect(invoke.mock.calls).toEqual([[read], [request], [read]]);
  expect(view.get("button").text()).toBe("Notification settings");
  await click();
  expect(invoke).toHaveBeenLastCalledWith(settings);
  finish(result("notDetermined"));
  await flushPromises();
  expect(view.get("button").text()).toBe("Try again");
  invoke.mockResolvedValueOnce(result("authorized"));
  await click();
  expect(invoke).toHaveBeenLastCalledWith(request);
  expect(view.find("button").exists()).toBe(false);
});

it("opens settings after denial and refreshes on return", async () => {
  invoke.mockResolvedValueOnce(result("denied"));
  await open();
  expect(view.get("button").text()).toBe("Open notification settings");
  await click();
  expect(invoke.mock.calls).toEqual([[read], [settings]]);
  await view.setProps({ active: false });
  invoke.mockResolvedValueOnce(result("authorized"));
  await view.setProps({ active: true });
  await flushPromises();
  expect(view.find("button").exists()).toBe(false);
});

it("keeps dismissal local and does not ask again on the next empty screen", async () => {
  await open();
  await click(".dismiss");
  expect(view.find("button").exists()).toBe(false);
  view.unmount();
  await open();
  expect(view.find("button").exists()).toBe(false);
  expect(invoke.mock.calls).toEqual([[read]]);
});

it("does not equate a helper timeout with a denial", async () => {
  await open();
  invoke.mockRejectedValueOnce(new Error("timeout"));
  await click();
  expect(invoke.mock.calls).toEqual([[read], [request], [read]]);
  expect(view.get("button").text()).toBe("Try again");
});

it.each(["authorized", "provisional", "unknown"])("leaves the empty screen unchanged for %s", async status => {
  invoke.mockResolvedValueOnce(result(status));
  await open();
  expect(view.find("button").exists()).toBe(false);
});
