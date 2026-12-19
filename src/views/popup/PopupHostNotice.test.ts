import { mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import en from "../../i18n/en";
import zh from "../../i18n/zh";
import PopupHostNotice, { type HostNoticeKind } from "./PopupHostNotice.vue";
import source from "./PopupHostNotice.vue?raw";
import { createCascade, styleBlock } from "./cssCascade.testkit";

function notice(kind: HostNoticeKind, options: { locale?: "en" | "zh"; busy?: boolean } = {}) {
  return mount(PopupHostNotice, {
    props: { kind, busy: options.busy },
    global: { plugins: [createI18n({ legacy: false, locale: options.locale ?? "en", messages: { en, zh } })] },
  });
}

const KINDS = ["updating", "reloading", "outdated", "modeSwitch", "recovered"] as const;

describe("what the capsule says", () => {
  it.each(["en", "zh"] as const)("keeps the full installation and reload details available in %s", async locale => {
    const copy = locale === "en" ? en : zh;
    const w = notice("pending", { locale });
    await w.setProps({ workspace: true });
    expect(w.get(".hn-sr").text()).toBe(copy.popup.update.pendingBanner);
    expect(w.find("button").exists()).toBe(false);
    await w.setProps({ kind: "reloading" });
    expect(w.get(".hn-head").text()).toBe(copy.popup.inbox.notice.reloadingWindow);
    expect(w.get(".hn-sr").text()).toBe(copy.popup.inbox.reloading);
    await w.setProps({ kind: "reloaded" });
    expect(w.get(".hn-sr").text()).toBe(copy.popup.inbox.reloaded);
    expect(w.get(".hn-head").text()).toBe(copy.popup.inbox.notice.reloaded);
  });

  it("says each state in a few words and keeps the full sentence as hover text and for a screen reader", () => {
    const sentences: Record<typeof KINDS[number], string> = {
      updating: en.popup.inbox.updating,
      reloading: en.popup.inbox.reloading,
      outdated: en.popup.inbox.hostOutdated,
      modeSwitch: en.popup.inbox.switchNewReady,
      recovered: en.popup.inbox.recovered,
    };
    for (const kind of KINDS) {
      const wrapper = notice(kind);
      const words = wrapper.get(".hn-text").text();
      expect(words.length, kind).toBeLessThan(sentences[kind].length);
      expect(wrapper.get(".host-notice").attributes("title"), kind).toBe(sentences[kind]);
      expect(wrapper.get(".hn-sr").text(), kind).toBe(sentences[kind]);
      // The short words are for the eyes only; the screen reader gets the sentence once, not both.
      expect(wrapper.get(".hn-text").attributes("aria-hidden"), kind).toBe("true");
    }
  });

  it("names what is kept or what to check next to the headline of the two states that have something to add", () => {
    expect(notice("updating").get(".hn-text").text()).toBe(`${en.popup.inbox.notice.updating} · ${en.popup.inbox.notice.updatingNote}`);
    expect(notice("recovered").get(".hn-text").text()).toBe(`${en.popup.inbox.notice.recovered} · ${en.popup.inbox.notice.recoveredNote}`);
    expect(notice("outdated").get(".hn-text").text()).toBe(en.popup.inbox.notice.outdated);
    expect(notice("modeSwitch").get(".hn-text").text()).toBe(en.popup.inbox.notice.switchNewReady);
    expect(notice("reloading").get(".hn-text").text()).toBe(en.popup.inbox.notice.reloading);
  });

  it.each(["en", "zh"] as const)("switches mode-change wording between Classic and Workspace in %s", async locale => {
    const copy = locale === "en" ? en : zh;
    const w = notice("modeSwitch", { locale });
    expect(w.get(".hn-head").text()).toBe(copy.popup.inbox.notice.switchNewReady);
    expect(w.get(".hn-sr").text()).toBe(copy.popup.inbox.switchNewReady);
    expect(w.get('[data-testid="host-notice-reload"]').text()).toBe(copy.popup.inbox.notice.reload);
    await w.setProps({ workspace: true });
    expect(w.get(".hn-head").text()).toBe(copy.popup.inbox.notice.switchClassicReady);
    expect(w.get(".hn-sr").text()).toBe(copy.popup.inbox.switchClassicReady);
    expect(w.get(".hn-note").text()).toBe(copy.popup.inbox.notice.keepDrafts);
  });

  it("is worded in both interface languages", () => {
    for (const kind of KINDS) {
      const english = notice(kind, { locale: "en" }).get(".hn-text").text();
      const chinese = notice(kind, { locale: "zh" }).get(".hn-text").text();
      expect(english, kind).toMatch(/^[\x20-\x7e…·]+$/);
      expect(chinese, kind).toMatch(/[\u4e00-\u9fff]/);
    }
  });

  it("alerts only for the reopened window, which asks the user to look at their input", () => {
    for (const kind of KINDS) {
      expect(notice(kind).get(".host-notice").attributes("role"), kind).toBe(kind === "recovered" ? "alert" : "status");
    }
  });
});

describe("what can be done with it", () => {
  it("offers reload and dismiss only on the outdated one, dismiss alone on the reopened one, and nothing while in progress", () => {
    const buttons = (kind: HostNoticeKind) => notice(kind).findAll("button").map(button => button.attributes("data-testid"));
    expect(buttons("outdated")).toEqual(["host-notice-reload", "host-notice-dismiss"]);
    expect(buttons("modeSwitch")).toEqual(["host-notice-reload", "host-notice-dismiss"]);
    expect(buttons("recovered")).toEqual(["host-notice-dismiss"]);
    expect(buttons("updating")).toEqual([]);
    expect(buttons("reloading")).toEqual([]);
  });

  it("shows a spinner while in progress and a dot otherwise", () => {
    for (const kind of KINDS) {
      const wrapper = notice(kind);
      const progress = kind === "updating" || kind === "reloading";
      expect(wrapper.find(".hn-spin").exists(), kind).toBe(progress);
      expect(wrapper.find(".hn-dot").exists(), kind).toBe(!progress);
    }
  });

  it("asks the page to reload or to put it away, and only when asked", async () => {
    const wrapper = notice("outdated");
    expect(wrapper.emitted("reload")).toBeUndefined();
    expect(wrapper.emitted("dismiss")).toBeUndefined();
    await wrapper.get('[data-testid="host-notice-reload"]').trigger("click");
    expect(wrapper.emitted("reload")).toHaveLength(1);
    await wrapper.get('[data-testid="host-notice-dismiss"]').trigger("click");
    expect(wrapper.emitted("dismiss")).toHaveLength(1);
  });

  it("holds both buttons while a reload is under way", () => {
    const wrapper = notice("outdated", { busy: true });
    for (const button of wrapper.findAll("button")) expect(button.attributes("disabled"), button.attributes("data-testid")).toBeDefined();
  });

  it("labels the dismiss button for a screen reader", () => {
    expect(notice("recovered").get('[data-testid="host-notice-dismiss"]').attributes("aria-label")).toBe(en.popup.inbox.dismiss);
  });
});

describe("dragging the window by it", () => {
  // Tauri starts a drag only when the pressed element itself carries the attribute, so every part that shows must carry it;
  // the buttons are the one place a press means something else.
  it("passes a press on the capsule and on every part of its words to the window, and keeps the buttons for themselves", () => {
    for (const kind of KINDS) {
      const wrapper = notice(kind);
      const capsule = wrapper.get(".host-notice").element;
      const draggable = [capsule, ...capsule.querySelectorAll(".hn-spin, .hn-dot, .hn-text, .hn-head, .hn-note")];
      for (const element of draggable) expect(element.hasAttribute("data-tauri-drag-region"), `${kind} ${element.className}`).toBe(true);
      for (const button of capsule.querySelectorAll("button")) expect(button.hasAttribute("data-tauri-drag-region"), kind).toBe(false);
    }
  });
});

describe("where the capsule sits", () => {
  const cascade = createCascade(styleBlock(source));
  beforeEach(() => { document.documentElement.classList.remove("macos"); });
  afterEach(() => { document.documentElement.classList.remove("macos"); document.body.innerHTML = ""; });

  function windowOf(layout: "native" | "grid") {
    document.body.innerHTML = `
      <div class="inbox-root ${layout === "native" ? "inbox-native" : ""}">
        <main class="inbox-body"><div class="host-notice-bar"><div class="host-notice"></div></div></main>
      </div>`;
    return { bar: document.querySelector(".host-notice-bar")!, capsule: document.querySelector(".host-notice")! };
  }

  it("is a thin row in the flow on Windows and Linux, which have no title strip to borrow", () => {
    const { bar } = windowOf("grid");
    expect(cascade(bar, "position")).toBeUndefined();
    expect(cascade(bar, "display")).toBe("flex");
  });

  it("is out of the flow on macOS, in the 30px title strip, so it pushes nothing down", () => {
    document.documentElement.classList.add("macos");
    const { bar } = windowOf("grid");
    expect(cascade(bar, "position")).toBe("absolute");
    expect(cascade(bar, "top")).toBe("0");
    expect(cascade(bar, "height")).toBe("30px");
    // Clear of the traffic lights on the left, and mirrored on the right so it stays centered.
    expect(cascade(bar, "padding")).toBe("0 88px");
  });

  it("lets presses through the bar to the draggable navbar under it, and keeps them for the capsule itself", () => {
    document.documentElement.classList.add("macos");
    const { bar, capsule } = windowOf("grid");
    expect(cascade(bar, "pointer-events")).toBe("none");
    expect(cascade(capsule, "pointer-events")).toBe("auto");
  });

  it("is as wide as the main column on the pinned canvas, which the attachment preview shares the window with", () => {
    document.documentElement.classList.add("macos");
    const { bar } = windowOf("native");
    expect(cascade(bar, "width")).toBe("var(--inbox-main)");
  });
});
