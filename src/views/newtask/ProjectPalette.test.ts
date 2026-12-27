import { mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { ConsoleHost } from "../../lib/desktopV7";
import type { NewTaskProject } from "../../lib/types";
import ProjectPalette from "./ProjectPalette.vue";

function makeProjects(count: number): NewTaskProject[] {
  return Array.from({ length: count }, (_, idx) => ({
    path: `/work/proj-${idx + 1}`,
    label: `Project ${idx + 1}`,
    pinned: idx < 2,
    source: "workspace",
  }));
}

function makeHosts(): ConsoleHost[] {
  return [
    { hostId: "local", hostName: "This Mac", online: true, receivePaused: false, brokerConnected: true, recentProjects: [], agents: [] },
    { hostId: "studio", hostName: "Mac Studio", online: true, receivePaused: false, brokerConnected: true, caps: { newTask: true }, recentProjects: [], agents: [] },
    { hostId: "air", hostName: "MacBook Air", online: false, receivePaused: false, brokerConnected: true, caps: { newTask: true }, recentProjects: [], agents: [] },
  ];
}

describe("ProjectPalette", () => {
  it("renders Top-4 frequent cards, deduplicates duplicate paths, and sorts pinned first", async () => {
    i18n.global.locale.value = "en";
    const projects: NewTaskProject[] = [
      { path: "/work/unpinned-1", label: "Unpinned 1", pinned: false, source: "workspace" },
      { path: "/work/proj-1", label: "Project 1", pinned: true, source: "workspace" },
      { path: "/work/proj-1", label: "Project 1 Duplicate", pinned: false, source: "todos" },
      ...makeProjects(6).slice(1),
    ];
    const w = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "/work/proj-1",
        projects,
        todoCounts: { "/work/proj-1": 3, "/work/proj-6": 2 },
      },
      global: { plugins: [i18n] },
    });

    const topPaths = w.findAll('[data-testid="nt-palette-top"] [data-project-path]').map((el) => el.attributes("data-project-path"));
    const restPaths = w.findAll('[data-testid="nt-palette-rest"] [data-project-path]').map((el) => el.attributes("data-project-path"));
    expect(topPaths).toEqual(["/work/proj-1", "/work/proj-2", "/work/unpinned-1", "/work/proj-3"]);
    expect(restPaths).toEqual(["/work/proj-4", "/work/proj-5", "/work/proj-6"]);
    // Zero overlap between Top-4 cards and the rest list, and duplicate path removed.
    expect(topPaths.filter((p) => restPaths.includes(p))).toEqual([]);
    expect(w.findAll('[data-project-path="/work/proj-1"]')).toHaveLength(1);
    const topBadge = w.get('[data-project-path="/work/proj-1"] .ntc-top-card-head .ntc-todo-count');
    expect(topBadge.text()).toBe("3");
    expect(topBadge.find(".ntc-todo-icon").exists()).toBe(true);
    expect(topBadge.attributes("title")).toBe("3 todos");
    expect(topBadge.attributes("aria-label")).toBe("3 todos");

    // On list rows, the todo badge sits beside the project name before the path so hover stars never shift it.
    const rowMain = w.get('[data-project-path="/work/proj-6"]');
    const rowChildren = Array.from(rowMain.element.children).map((el) => el.className.toString());
    expect(rowChildren.indexOf("ntc-todo-count")).toBeGreaterThan(rowChildren.indexOf("ntc-proj-row-name"));
    expect(rowChildren.indexOf("ntc-todo-count")).toBeLessThan(rowChildren.indexOf("ntc-proj-row-path"));
    expect(rowMain.get(".ntc-todo-count").text()).toBe("2");
    expect(rowMain.find(".ntc-todo-count .ntc-todo-icon").exists()).toBe(true);
    expect(rowMain.get(".ntc-todo-count").attributes("title")).toBe("2 todos");

    // Searching merges everything into a single filtered list under the stationary search input.
    await w.get('[data-testid="nt-project-search"]').setValue("proj-2");
    expect(w.find('[data-testid="nt-palette-top"]').exists()).toBe(false);
    expect(w.findAll('[data-testid="nt-palette-rest"] [data-project-path]').map((el) => el.attributes("data-project-path"))).toEqual([
      "/work/proj-2",
    ]);

    w.unmount();
  });

  it("displays and searches remote displayPath while emitting wire ID and inherits Git-root todo counts locally", async () => {
    i18n.global.locale.value = "en";
    const remoteW = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "studio",
        selectedHost: "studio",
        selectedProject: "",
        projects: [{ path: "ws-opaque-1", displayPath: "/Users/me/studio-app", label: "studio-app", pinned: false, source: "workspace" }],
      },
      global: { plugins: [i18n] },
    });
    expect(remoteW.get('[data-project-path="ws-opaque-1"]').text()).toContain("/Users/me/studio-app");
    expect(remoteW.get('[data-project-path="ws-opaque-1"]').text()).not.toContain("ws-opaque-1");
    await remoteW.get('[data-testid="nt-project-search"]').setValue("Users/me/studio");
    await remoteW.get('[data-testid="nt-project-search"]').trigger("keydown", { key: "Enter" });
    expect(remoteW.emitted("selectProject")).toEqual([["ws-opaque-1"]]);
    remoteW.unmount();

    const localSubdirW = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: [],
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "",
        projects: [{ path: "/work/repo/packages/web", label: "web", pinned: false, source: "workspace" }],
        todoCounts: { "/work/repo": 4 },
      },
      global: { plugins: [i18n] },
    });
    expect(localSubdirW.get('[data-project-path="/work/repo/packages/web"] .ntc-todo-count').text()).toBe("4");
    localSubdirW.unmount();
  });

  it("supports keyboard navigation, Enter selection, Escape cancel, IME guard, and Device tab switching", async () => {
    i18n.global.locale.value = "en";
    const w = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "",
        projects: makeProjects(6),
      },
      global: { plugins: [i18n] },
    });

    const input = w.get('[data-testid="nt-project-search"]');
    // Always shows explicit Choose a project heading and Cancel button inside the palette header.
    expect(w.get('[data-testid="nt-palette-heading"]').text()).toBe("Choose a project");
    expect(w.find('[data-testid="nt-palette-cancel"]').exists()).toBe(true);
    // Initial open leaves both the search box and all cards unhighlighted.
    expect(document.activeElement).not.toBe(input.element);
    expect(w.find(".kbd-active").exists()).toBe(false);
    // Pressing Enter before typing or arrow navigation does not pick an unhighlighted card.
    await input.trigger("keydown", { key: "Enter" });
    expect(w.emitted("selectProject")).toBeUndefined();
    // Legacy IME Enter (keyCode 229) must not pick a project.
    await input.trigger("keydown", { key: "Enter", keyCode: 229 });
    expect(w.emitted("selectProject")).toBeUndefined();

    // ArrowDown from neutral selects card 1, then card 2, then card 3.
    await input.trigger("keydown", { key: "ArrowDown" });
    await input.trigger("keydown", { key: "ArrowDown" });
    await input.trigger("keydown", { key: "ArrowDown" });
    await input.trigger("keydown", { key: "Enter" });
    expect(w.emitted("selectProject")).toEqual([["/work/proj-3"]]);

    // Tabbing directly to card 3 (without pre-aligning kbdIndex via arrows) synchronizes kbdIndex on focus,
    // so ArrowDown advances directly to card 4 instead of restarting from card 2.
    await input.setValue("");
    const card3 = w.get<HTMLButtonElement>('[data-project-path="/work/proj-3"]');
    await card3.trigger("focus");
    await card3.trigger("keydown", { key: "ArrowDown" });
    expect(w.get('[data-project-path="/work/proj-4"]').classes()).toContain("kbd-active");

    await input.trigger("keydown", { key: "Escape" });
    expect(w.emitted("cancel")).toHaveLength(1);

    // Offline Mac tab is disabled; online remote Mac emits selectHost.
    expect(w.get('[data-host-id="air"]').attributes("disabled")).toBeDefined();
    await w.get('[data-host-id="studio"]').trigger("click");
    expect(w.emitted("selectHost")).toEqual([["studio"]]);
    await w.setProps({ hosts: makeHosts().map((host) => ({ ...host, caps: { newTask: false } })) });
    expect(w.get('[data-host-id="studio"]').attributes("disabled")).toBeDefined();
    expect(w.get('[data-host-id="local"]').attributes("disabled")).toBeDefined();

    w.unmount();
  });

  it("blocks Enter from selecting hidden cached projects during loading, offline, or error states", async () => {
    i18n.global.locale.value = "en";
    const cached = makeProjects(4);

    const loadingW = mount(ProjectPalette, {
      props: { open: true, hosts: [], browseHost: "local", selectedHost: "local", selectedProject: "", projects: cached, loading: true },
      global: { plugins: [i18n] },
    });
    expect(loadingW.find(".nt-spinner").exists()).toBe(true);
    await loadingW.get('[data-testid="nt-project-search"]').trigger("keydown", { key: "Enter" });
    expect(loadingW.emitted("selectProject")).toBeUndefined();
    loadingW.unmount();

    const offlineW = mount(ProjectPalette, {
      props: { open: true, hosts: makeHosts(), browseHost: "air", selectedHost: "local", selectedProject: "", projects: cached, error: "MacBook Air is offline" },
      global: { plugins: [i18n] },
    });
    expect(offlineW.get(".nt-error").text()).toContain("MacBook Air");
    await offlineW.get('[data-testid="nt-project-search"]').trigger("keydown", { key: "Enter" });
    expect(offlineW.emitted("selectProject")).toBeUndefined();
    offlineW.unmount();

    const emptyW = mount(ProjectPalette, {
      props: { open: true, hosts: [], browseHost: "local", selectedHost: "local", selectedProject: "", projects: [] },
      global: { plugins: [i18n] },
    });
    expect(emptyW.find(".nt-empty-title").exists()).toBe(true);
    emptyW.unmount();
  });

  it("offers one-click pin toggles on local projects without selecting the project and hides them on remote hosts", async () => {
    i18n.global.locale.value = "en";
    const projects = makeProjects(6);
    const localW = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "",
        projects,
      },
      global: { plugins: [i18n] },
    });

    const pinnedBtn = localW.get('[data-pin-path="/work/proj-1"]');
    expect(pinnedBtn.attributes("aria-pressed")).toBe("true");
    expect(pinnedBtn.attributes("aria-label")).toBe("Unpin: Project 1");
    await pinnedBtn.trigger("click");
    expect(localW.emitted("togglePin")).toEqual([[projects[0]]]);
    expect(localW.emitted("selectProject")).toBeUndefined();

    const rowPinBtn = localW.get('[data-pin-path="/work/proj-6"]');
    expect(rowPinBtn.attributes("aria-pressed")).toBe("false");
    expect(rowPinBtn.attributes("aria-label")).toBe("Pin: Project 6");
    await rowPinBtn.trigger("click");
    expect(localW.emitted("togglePin")).toHaveLength(2);
    expect(localW.emitted("selectProject")).toBeUndefined();

    // Promoting project 6 into the Top-4 cards keeps project 6 keyboard-active and restores focus
    // inside the modal dialog so keyboard navigation does not fall out to document.body.
    const host = document.createElement("div");
    document.body.appendChild(host);
    const focusW = mount(ProjectPalette, {
      attachTo: host,
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "",
        projects,
      },
      global: { plugins: [i18n] },
    });
    await focusW.vm.$nextTick();
    const proj6Pin = focusW.get<HTMLButtonElement>('[data-pin-path="/work/proj-6"]');
    proj6Pin.element.focus();
    await proj6Pin.trigger("click");
    const promoted = projects.map((p) => (p.path === "/work/proj-6" ? { ...p, pinned: true } : p));
    await focusW.setProps({ projects: promoted });
    expect(focusW.get('[data-project-path="/work/proj-6"]').classes()).toContain("kbd-active");
    expect(document.activeElement).toBe(focusW.get('[data-pin-path="/work/proj-6"]').element);
    focusW.unmount();
    host.remove();
    localW.unmount();

    const remoteW = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "studio",
        selectedHost: "studio",
        selectedProject: "",
        projects: [{ path: "ws-1", displayPath: "/work/remote", label: "remote", pinned: true, source: "workspace" }],
      },
      global: { plugins: [i18n] },
    });
    expect(remoteW.find('[data-pin-path]').exists()).toBe(false);
    expect(remoteW.find(".ntc-pin-static .ntc-star").exists()).toBe(true);
    remoteW.unmount();
  });

  it("formats singular and localized todo badge labels and keeps pin hover animation free of width reflow", async () => {
    i18n.global.locale.value = "en";
    const enW = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "",
        projects: makeProjects(2),
        todoCounts: { "/work/proj-1": 1 },
      },
      global: { plugins: [i18n] },
    });
    expect(enW.get('[data-project-path="/work/proj-1"] .ntc-todo-count').attributes("title")).toBe("1 todo");
    enW.unmount();

    i18n.global.locale.value = "zh";
    const zhW = mount(ProjectPalette, {
      props: {
        open: true,
        hosts: makeHosts(),
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "",
        projects: makeProjects(2),
        todoCounts: { "/work/proj-1": 7 },
      },
      global: { plugins: [i18n] },
    });
    expect(zhW.get('[data-project-path="/work/proj-1"] .ntc-todo-count').attributes("title")).toBe("7 条待办");
    zhW.unmount();

    // Regression guard: hover pin reveal must only animate opacity/transform, never width or margin-left.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync("src/views/newtask/newtask.css", "utf8");
    const pinRule = css.match(/\.ntc-pin-btn\s*\{[^}]*\}/)?.[0] ?? "";
    expect(pinRule).toContain("opacity");
    expect(pinRule).not.toMatch(/\bwidth\s*:\s*0\b/);
    expect(pinRule).not.toMatch(/transition[^;]*\bwidth\b/);
    expect(pinRule).not.toMatch(/transition[^;]*\bmargin-left\b/);
    const rowNameRule = css.match(/\.ntc-proj-row-name\s*\{[^}]*\}/)?.[0] ?? "";
    expect(rowNameRule).toContain("flex: none;");
  });

  it("renders flat without scrim or duplicate header when embedded inside the centered Sheet", async () => {
    const w = mount(ProjectPalette, {
      props: {
        open: true,
        embedded: true,
        hosts: makeHosts(),
        browseHost: "local",
        selectedHost: "local",
        selectedProject: "",
        projects: makeProjects(5),
      },
      global: { plugins: [i18n] },
    });
    expect(w.find(".ntc-palette-scrim").exists()).toBe(false);
    expect(w.find('[data-testid="nt-palette-cancel"]').exists()).toBe(false);
    expect(w.find(".ntc-palette-embedded").exists()).toBe(true);
    await w.get('[data-project-path="/work/proj-1"]').trigger("click");
    expect(w.emitted("selectProject")).toEqual([["/work/proj-1"]]);
    w.unmount();
  });
});
