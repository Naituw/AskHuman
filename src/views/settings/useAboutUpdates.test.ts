// The About page's update checks: what a check asked for while another one runs does. Opening the page starts a quiet check, and the
// application menu's "Check for Updates…" asks for a manual one right behind it.
import { mount } from "@vue/test-utils";
import { defineComponent, h } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { UpdateInfo } from "../../lib/types";
import { useAboutUpdates } from "./useAboutUpdates";

const ipc = vi.hoisted(() => ({
  updateCheck: vi.fn(), getAppVersion: vi.fn(), updatePrepare: vi.fn(), updateGetNotes: vi.fn(),
}));

vi.mock("../../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/ipc")>()),
  ...ipc,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

function info(latestVersion: string): UpdateInfo {
  return {
    available: false,
    currentVersion: "1.0.0",
    latestVersion,
    releaseNotes: "",
    sourceUrl: "",
    isNpm: false,
    applyMode: "automatic",
    manualCommand: "",
  };
}

/** An answer that arrives when the test says so. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function about() {
  let api!: ReturnType<typeof useAboutUpdates>;
  mount(
    defineComponent({
      setup() {
        api = useAboutUpdates();
        return () => h("div");
      },
    }),
    { global: { plugins: [i18n] } },
  );
  return api;
}

beforeEach(() => {
  ipc.updateCheck.mockReset();
  ipc.getAppVersion.mockReset();
  ipc.updatePrepare.mockReset();
  ipc.getAppVersion.mockResolvedValue("1.0.0");
});

describe("checkUpdate", () => {
  it("checks the badge without fetching release notes until About requests them", async () => {
    ipc.updateCheck.mockResolvedValue({ ...info("1.1.0"), available: true });
    ipc.updateGetNotes.mockResolvedValue("**New**");
    const page = about();
    await page.checkUpdate(false);
    expect(page.updateInfo.value?.available).toBe(true);
    expect(ipc.updateGetNotes).not.toHaveBeenCalled();
    await page.loadUpdateNotes(page.updateInfo.value);
    expect(ipc.updateGetNotes).toHaveBeenCalledWith(true);
    expect(page.notesHtml.value).toContain("<strong>New</strong>");
  });

  it("runs the check it is asked for when none is running", async () => {
    ipc.updateCheck.mockResolvedValue(info("1.0.1"));
    const page = about();

    await page.checkUpdate(true);

    expect(ipc.updateCheck).toHaveBeenCalledTimes(1);
    expect(ipc.updateCheck).toHaveBeenCalledWith(true);
    expect(page.updateInfo.value?.latestVersion).toBe("1.0.1");
    expect(page.updateChecking.value).toBe(false);
  });

  it("runs a later check once the earlier one is over", async () => {
    ipc.updateCheck.mockResolvedValueOnce(info("1.0.1")).mockResolvedValueOnce(info("1.0.2"));
    const page = about();

    await page.checkUpdate(false);
    await page.checkUpdate(false);

    expect(ipc.updateCheck).toHaveBeenCalledTimes(2);
    expect(page.updateInfo.value?.latestVersion).toBe("1.0.2");
  });

  it.each([
    ["a quiet check asked for while a quiet one runs", false, false],
    ["a quiet check asked for while a manual one runs", true, false],
    ["a manual check asked for while a manual one runs", true, true],
  ])("joins the running check for %s", async (_name, running, asked) => {
    const answer = deferred<UpdateInfo>();
    ipc.updateCheck.mockReturnValueOnce(answer.promise);
    const page = about();

    const first = page.checkUpdate(running);
    const second = page.checkUpdate(asked);
    answer.resolve(info("1.0.1"));
    await Promise.all([first, second]);

    expect(ipc.updateCheck).toHaveBeenCalledTimes(1);
    expect(ipc.updateCheck).toHaveBeenCalledWith(running);
  });

  it("follows a quiet check with the manual one asked for while it ran", async () => {
    const quiet = deferred<UpdateInfo>();
    ipc.updateCheck.mockReturnValueOnce(quiet.promise).mockResolvedValueOnce(info("1.0.2"));
    const page = about();

    void page.checkUpdate(false);
    const manual = page.checkUpdate(true);
    // The manual check does not start next to the quiet one: its fresh answer must be the last word.
    expect(ipc.updateCheck).toHaveBeenCalledTimes(1);
    expect(ipc.updateCheck).toHaveBeenLastCalledWith(false);
    expect(page.updateChecking.value).toBe(true);

    quiet.resolve(info("1.0.1"));
    await manual;

    expect(ipc.updateCheck).toHaveBeenCalledTimes(2);
    expect(ipc.updateCheck).toHaveBeenLastCalledWith(true);
    expect(page.updateInfo.value?.latestVersion).toBe("1.0.2");
    expect(page.updateChecking.value).toBe(false);
  });

  it("asks for one fresh answer when several manual checks queue behind a quiet one", async () => {
    const quiet = deferred<UpdateInfo>();
    ipc.updateCheck.mockReturnValueOnce(quiet.promise).mockResolvedValueOnce(info("1.0.2"));
    const page = about();

    void page.checkUpdate(false);
    const first = page.checkUpdate(true);
    const second = page.checkUpdate(true);
    quiet.resolve(info("1.0.1"));
    await Promise.all([first, second]);

    expect(ipc.updateCheck.mock.calls).toEqual([[false], [true]]);
  });

  it("shows the failure of a check and lets the next one run", async () => {
    ipc.updateCheck.mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(info("1.0.1"));
    const page = about();

    await page.checkUpdate(true);
    expect(page.updateError.value).toContain("offline");
    expect(page.updateChecking.value).toBe(false);

    await page.checkUpdate(true);
    expect(page.updateError.value).toBe("");
    expect(page.updateInfo.value?.latestVersion).toBe("1.0.1");
  });

  it("ignores prepareManualUpdate for externally-managed installations", async () => {
    ipc.updateCheck.mockResolvedValueOnce({
      ...info("1.0.1"),
      available: true,
      applyMode: "externallyManaged",
    });
    const page = about();

    await page.checkUpdate(true);
    await page.prepareManualUpdate();

    expect(ipc.updatePrepare).not.toHaveBeenCalled();
  });
});
