// The DeepSeek Harness page's task-creation part: which route a new task tries first, and the hosts
// whose AskHuman plugin is connected with what each can do (docs/specs/deepseek-harness-integration.md §6.8).
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { ref } from "vue";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import DshHostSettings from "./DshHostSettings.vue";
import { i18n } from "../../i18n";
import type { DshHost } from "../../lib/ipc";

const api = vi.hoisted(() => ({
  launch: vi.fn(),
  persist: vi.fn(),
  context: vi.fn(),
}));
vi.mock("../../lib/ipc", () => ({ dshLaunchStatus: api.launch }));
vi.mock("./context", () => ({ useSettingsContext: api.context }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

let wrapper: VueWrapper | undefined;

const config = ref<{ dshHost?: { launchPreference?: string } }>({ dshHost: { launchPreference: "desktop" } });

const host = (patch: Partial<DshHost> = {}): DshHost => ({
  id: "host-1",
  pid: 4242,
  profile: "default",
  dshVersion: "0.2.2-rc.5",
  home: "/Users/me/.dsh",
  launchId: null,
  send: true,
  steer: true,
  create: true,
  catalog: true,
  title: true,
  missing: [],
  connectedAt: 1_700_000_000_000,
  ...patch,
});
const launch = (preference = "desktop", target: string | null = preference, patch: Record<string, unknown> = {}) => ({
  preference,
  target,
  desktopAvailable: target === "desktop",
  terminalAvailable: target === "terminal",
  desktopReason: target === "desktop" ? null : "noHost",
  terminalReason: target === "terminal" ? null : "cliNotDetected",
  integrated: true,
  hosts: [],
  ...patch,
});

beforeEach(() => {
  config.value = { dshHost: { launchPreference: "desktop" } };
  api.launch.mockReset().mockResolvedValue(launch());
  api.persist.mockReset().mockResolvedValue(undefined);
  api.context.mockReturnValue({
    config,
    acceptExternalValue: (path: string, value: unknown) => Object.assign(config.value.dshHost!, { [path.split(".")[1]]: value }),
    persist: api.persist,
    modeBusy: ref({ dsh: false }),
  });
  i18n.global.locale.value = "en";
});
afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
});

async function mountRow() {
  wrapper = mount(DshHostSettings, { global: { plugins: [i18n] } });
  await flushPromises();
  return wrapper;
}
const buttons = (row: VueWrapper) => row.findAll(".segmented button");
const statusText = (row: VueWrapper) => row.get('[data-testid="dsh-launch-status"]').text();

// --- which route a task tries first ---

it("shows the running host as the default route and adds nothing while a new task will use what is chosen", async () => {
  const row = await mountRow();
  expect(buttons(row)).toHaveLength(2);
  expect(buttons(row)[0].text()).toBe("Prefer a running DeepSeek Harness");
  expect(buttons(row)[0].attributes("aria-pressed")).toBe("true");
  expect(buttons(row)[1].attributes("aria-pressed")).toBe("false");
  expect(row.find('[data-testid="dsh-launch-status"]').exists()).toBe(false);
});

it("explains why the host is not what will be used, in the words of the backend's reason", async () => {
  api.launch.mockResolvedValue(launch("desktop", "terminal"));
  const row = await mountRow();
  expect(statusText(row)).toBe(
    "New tasks will use dsh web in a terminal (no DeepSeek Harness is connected to AskHuman (open dsh web or the Desktop App first))",
  );
});

it("says why nothing can start when neither route works", async () => {
  api.launch.mockResolvedValue(launch("desktop", null));
  const row = await mountRow();
  expect(statusText(row)).toBe(
    "Unable to start: no DeepSeek Harness is connected to AskHuman (open dsh web or the Desktop App first); the dsh command was not detected",
  );
});

it("saves the choice and then reads again which route a new task would use", async () => {
  const row = await mountRow();
  api.launch.mockClear();
  api.launch.mockResolvedValue(launch("terminal", "terminal"));
  await buttons(row)[1].trigger("click");
  await flushPromises();
  expect(config.value.dshHost?.launchPreference).toBe("terminal");
  expect(api.persist).toHaveBeenCalledTimes(1);
  expect(api.launch).toHaveBeenCalledTimes(1);
  expect(api.launch).toHaveBeenCalledWith(true);
});

it("puts the choice back when it could not be saved", async () => {
  const row = await mountRow();
  api.persist.mockRejectedValueOnce(new Error("save failed"));
  await buttons(row)[1].trigger("click");
  await flushPromises();
  expect(config.value.dshHost?.launchPreference).toBe("desktop");
  expect(row.get('[role="alert"]').text()).toContain("save failed");
});

it("defaults to the host when the configuration has not heard of the preference yet", async () => {
  config.value = {};
  const row = await mountRow();
  expect(buttons(row)[0].attributes("aria-pressed")).toBe("true");
});

// --- the hosts ---

it("says none is connected, and what to do about it", async () => {
  const row = await mountRow();
  expect(row.get('[data-testid="dsh-no-hosts"]').text()).toContain("None is connected");
  expect(row.text()).toContain("Connected DeepSeek Harness (0)");
});

it("lists each connected host with what it can do and its process, version and home", async () => {
  api.launch.mockResolvedValue(launch("desktop", "desktop", { hosts: [host(), host({ id: "host-2", pid: 77, profile: null, dshVersion: null, home: null })] }));
  const row = await mountRow();
  expect(row.text()).toContain("Connected DeepSeek Harness (2)");
  const first = row.get('[data-testid="dsh-host-4242"]');
  expect(first.text()).toContain("default");
  expect(first.text()).toContain("Sends messages");
  expect(first.text()).toContain("Steers running sessions");
  expect(first.text()).toContain("Creates tasks");
  expect(first.text()).toContain("Lists models");
  expect(first.text()).toContain("Writes session titles");
  expect(first.text()).toContain("Process 4242 · version 0.2.2-rc.5 · /Users/me/.dsh");
  // A host that reported nothing about itself is still named by what it is.
  const second = row.get('[data-testid="dsh-host-77"]');
  expect(second.text()).toContain("dsh");
  expect(second.text()).toContain("Process 77");
  expect(row.find('[data-testid="dsh-no-hosts"]').exists()).toBe(false);
});

it("names what a host cannot do, so only that one thing reads as off", async () => {
  api.launch.mockResolvedValue(
    launch("desktop", "desktop", { hosts: [host({ create: false, catalog: false, missing: ["workspaces.create", "models.catalog"] })] }),
  );
  const row = await mountRow();
  const item = row.get('[data-testid="dsh-host-4242"]');
  expect(item.text()).toContain("Not available: workspaces.create");
  expect(item.text()).toContain("Not available: models.catalog");
  // The pills carry the same story for the eye: send, steer and titles are on, create and catalog are muted.
  expect(item.findAll(".sx-pill.ok").map((pill) => pill.text())).toEqual(["Sends messages", "Steers running sessions", "Writes session titles"]);
  expect(item.findAll(".sx-pill.muted").map((pill) => pill.text())).toEqual(["Creates tasks", "Lists models"]);
});

it("shows a host that cannot rename a session as unable to write titles, and nothing else off", async () => {
  api.launch.mockResolvedValue(
    launch("desktop", "desktop", {
      hosts: [host({ title: false, missing: ["title: the host has no session controller that renames a session"] })],
    }),
  );
  const row = await mountRow();
  const item = row.get('[data-testid="dsh-host-4242"]');
  expect(item.text()).toContain("Not available: title: the host has no session controller that renames a session");
  expect(item.findAll(".sx-pill.muted").map((pill) => pill.text())).toEqual(["Writes session titles"]);
  expect(item.findAll(".sx-pill.ok").map((pill) => pill.text())).toEqual(["Sends messages", "Steers running sessions", "Creates tasks", "Lists models"]);
});

it("shows live steering independently of sending to an idle session", async () => {
  api.launch.mockResolvedValue(launch("desktop", "desktop", { hosts: [host({ send: false, create: false })] }));
  const item = (await mountRow()).get('[data-testid="dsh-host-4242"]');
  expect(item.findAll(".sx-pill.ok").map((pill) => pill.text())).toContain("Steers running sessions");
  expect(item.findAll(".sx-pill.muted").map((pill) => pill.text())).toContain("Sends messages");
});

it("reads the hosts again when asked to", async () => {
  const row = await mountRow();
  api.launch.mockClear();
  const refresh = row.findAll("button").find((button) => button.text() === i18n.global.t("desktop.refresh"));
  expect(refresh).toBeDefined();
  await refresh!.trigger("click");
  await flushPromises();
  expect(api.launch).toHaveBeenCalledTimes(1);
});
