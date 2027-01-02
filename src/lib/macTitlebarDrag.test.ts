import { afterEach, describe, expect, it, vi } from "vitest";
import {
  collectTitlebarDragRects,
  isMacOverlayView,
  mountMacTitlebarDrag,
  subtractRects,
  type DragRect,
} from "./macTitlebarDrag";

function mockRect(el: Element, x: number, y: number, width: number, height: number) {
  Object.defineProperty(el, "getBoundingClientRect", {
    configurable: true,
    value: () => ({
      x,
      y,
      left: x,
      top: y,
      right: x + width,
      bottom: y + height,
      width,
      height,
      toJSON: () => ({}),
    }),
  });
}

describe("macTitlebarDrag", () => {
  afterEach(() => {
    document.body.innerHTML = "";
    delete window.__ahTitlebarDragMoved;
    delete window.__ahTitlebarDragResync;
  });

  it("identifies macOS Overlay views vs borderless auxiliary windows", () => {
    expect(isMacOverlayView("popup")).toBe(true);
    expect(isMacOverlayView("popup-inbox")).toBe(true);
    expect(isMacOverlayView("agents")).toBe(true);
    expect(isMacOverlayView("history")).toBe(true);
    expect(isMacOverlayView("settings")).toBe(true);
    expect(isMacOverlayView("todos")).toBe(true);
    expect(isMacOverlayView("popup-peek")).toBe(false);
    expect(isMacOverlayView("popup-flight")).toBe(false);
    expect(isMacOverlayView("popup-mini")).toBe(false);
    expect(isMacOverlayView("away-capsule")).toBe(false);
  });

  it("subtracts blocking rectangles accurately into disjoint residual pieces", () => {
    const base: DragRect[] = [{ x: 0, y: 0, width: 800, height: 50 }];
    const blockers: DragRect[] = [{ x: 240, y: 0, width: 6, height: 50 }];
    expect(subtractRects(base, blockers)).toEqual([
      { x: 0, y: 0, width: 240, height: 50 },
      { x: 246, y: 0, width: 554, height: 50 },
    ]);
  });

  it("keeps persistent workspace headers and buttons draggable while excluding divider, content, and popovers", () => {
    document.body.innerHTML = `
      <div class="inbox-root">
        <aside class="inbox-sidebar">
          <header class="workspace-list-head" data-tauri-drag-region="deep">
            <button type="button" class="toggle">Toggle</button>
          </header>
        </aside>
        <div class="inbox-divider" role="separator"></div>
        <main class="inbox-body" data-tauri-drag-region="">
          <div class="popup">
            <header class="navbar" data-tauri-drag-region="deep">
              <button type="button" class="workspace-session">Session</button>
              <button type="button" class="workspace-folder">Folder</button>
              <div class="update-popover" data-tauri-drag-region="false">Update</div>
            </header>
            <div class="content">Body text</div>
          </div>
        </main>
      </div>
    `;

    mockRect(document.querySelector(".workspace-list-head")!, 0, 0, 240, 68);
    mockRect(document.querySelector(".inbox-divider")!, 240, 0, 6, 600);
    mockRect(document.querySelector(".inbox-body")!, 246, 0, 554, 600);
    mockRect(document.querySelector(".popup")!, 246, 0, 554, 600);
    mockRect(document.querySelector(".navbar")!, 246, 0, 554, 50);
    mockRect(document.querySelector(".workspace-session")!, 264, 9, 180, 32);
    mockRect(document.querySelector(".workspace-folder")!, 454, 9, 120, 32);
    mockRect(document.querySelector(".update-popover")!, 650, 40, 140, 80);
    mockRect(document.querySelector(".content")!, 246, 50, 554, 550);

    const rects = collectTitlebarDragRects(document, 68);
    // Sidebar head stays whole; navbar keeps buttons draggable, cuts out update-popover (650..790, 40..50);
    // `.inbox-body` below y=50 is occluded by `.popup`, so y=50..68 on the right is excluded.
    expect(rects).toEqual([
      { x: 0, y: 0, width: 240, height: 68 },
      { x: 246, y: 0, width: 554, height: 40 },
      { x: 246, y: 40, width: 404, height: 10 },
      { x: 790, y: 40, width: 10, height: 10 },
    ]);
  });

  it("scopes allowlist strictly to the topmost open top-layer dialog", () => {
    document.body.innerHTML = `
      <header class="navbar" data-tauri-drag-region="deep"></header>
      <dialog class="inbox-settings" open>
        <div class="settings-drag" data-tauri-drag-region></div>
        <div class="settings-panel">
          <input type="search" class="sx-search" />
        </div>
      </dialog>
    `;
    mockRect(document.querySelector(".navbar")!, 0, 0, 800, 68);
    mockRect(document.querySelector("dialog")!, 0, 0, 800, 600);
    mockRect(document.querySelector(".settings-drag")!, 0, 0, 800, 50);
    mockRect(document.querySelector(".sx-search")!, 20, 54, 200, 28);

    expect(collectTitlebarDragRects(document, 68)).toEqual([
      { x: 0, y: 0, width: 800, height: 50 },
    ]);
  });

  it("subtracts header search inputs and open menus from non-deep headers", () => {
    document.body.innerHTML = `
      <header class="hist-header" data-tauri-drag-region>
        <span class="hist-title" data-tauri-drag-region>History</span>
        <button type="button" class="scope-btn">Scope</button>
        <input type="search" class="hdr-input" />
        <div class="scope-menu" role="menu">Menu</div>
      </header>
    `;
    mockRect(document.querySelector(".hist-header")!, 0, 0, 800, 64);
    mockRect(document.querySelector(".hist-title")!, 80, 30, 120, 24);
    mockRect(document.querySelector(".scope-btn")!, 500, 30, 90, 24);
    mockRect(document.querySelector(".hdr-input")!, 600, 30, 180, 24);
    mockRect(document.querySelector(".scope-menu")!, 500, 56, 200, 140);

    const rects = collectTitlebarDragRects(document, 68);
    // Input (600..780, 30..54) and open menu (500..700, 56..64) are subtracted, while scope-btn stays draggable.
    expect(rects.some((r) => r.x <= 510 && r.x + r.width >= 580 && r.y <= 35 && r.y + r.height >= 50)).toBe(true);
    for (const r of rects) {
      // No allowed rect may overlap the search input center (690, 42) or menu overlap (600, 60).
      expect(r.x <= 690 && r.x + r.width >= 690 && r.y <= 42 && r.y + r.height >= 42).toBe(false);
      expect(r.x <= 600 && r.x + r.width >= 600 && r.y <= 60 && r.y + r.height >= 60).toBe(false);
    }
  });

  it("suppresses button click after a native or screen-delta drag while allowing pure clicks and keyboard activation", () => {
    document.body.innerHTML = `
      <header class="navbar" data-tauri-drag-region="deep">
        <button id="session" type="button">Session</button>
      </header>
    `;
    const header = document.querySelector(".navbar")!;
    const button = document.getElementById("session")!;
    mockRect(header, 0, 0, 800, 50);
    mockRect(button, 100, 10, 180, 30);

    const clicks = vi.fn();
    button.addEventListener("click", clicks);

    const send = vi.fn();
    const handle = mountMacTitlebarDrag({ send });
    expect(send).toHaveBeenCalledTimes(1);

    // 1. Pure click (0px movement) passes through cleanly.
    button.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 150, clientY: 25, screenX: 500, screenY: 200 }));
    window.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, button: 0, clientX: 150, clientY: 25, screenX: 500, screenY: 200 }));
    button.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1, screenX: 500, screenY: 200 }));
    expect(clicks).toHaveBeenCalledTimes(1);

    // 2. Native window move callback suppresses the release click even if screenX returned to start.
    button.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 150, clientY: 25, screenX: 500, screenY: 200 }));
    window.__ahTitlebarDragMoved?.();
    window.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, button: 0, clientX: 150, clientY: 25, screenX: 500, screenY: 200 }));
    button.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1, screenX: 500, screenY: 200 }));
    expect(clicks).toHaveBeenCalledTimes(1);

    // 3. Synchronous screen movement >= 4px suppresses click even without native callback.
    button.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0, clientX: 150, clientY: 25, screenX: 500, screenY: 200 }));
    window.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, button: 0, clientX: 150, clientY: 25, screenX: 512, screenY: 200 }));
    window.dispatchEvent(new MouseEvent("pointerup", { bubbles: true, button: 0, clientX: 150, clientY: 25, screenX: 512, screenY: 200 }));
    button.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1, screenX: 512, screenY: 200 }));
    expect(clicks).toHaveBeenCalledTimes(1);

    // 4. Keyboard activation (detail === 0) is never suppressed.
    button.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 0 }));
    expect(clicks).toHaveBeenCalledTimes(2);

    handle.dispose();
  });

  it("collects a full-band draggable rect for HistoryView default header so native holes become empty", () => {
    document.body.innerHTML = `
      <header class="hist-header" data-tauri-drag-region>
        <span class="hist-title" data-tauri-drag-region>History</span>
        <div class="hist-tools">
          <div class="scope-wrap">
            <button type="button" class="scope-btn">All projects · All sessions</button>
          </div>
          <div class="clear-wrap">
            <button type="button" class="clear-btn">Clean up</button>
          </div>
        </div>
      </header>
    `;
    mockRect(document.querySelector(".hist-header")!, 0, 0, 820, 71);
    mockRect(document.querySelector(".hist-title")!, 14, 38, 360, 18);
    mockRect(document.querySelector(".scope-btn")!, 420, 30, 300, 30);
    mockRect(document.querySelector(".clear-btn")!, 728, 30, 78, 30);

    expect(collectTitlebarDragRects(document, 120)).toEqual([
      { x: 0, y: 0, width: 820, height: 71 },
      { x: 14, y: 38, width: 360, height: 18 },
    ]);
  });

  it("skips decoration style frames but still measures mixed controls, layout and window changes", async () => {
    document.body.innerHTML = '<header data-tauri-drag-region><input></header><span data-drag-decoration></span>';
    const header = document.querySelector("header")!;
    const input = document.querySelector("input")!;
    const ripple = document.querySelector("span")!;
    const measure = vi.fn(() => new DOMRect(0, 0, 800, 60));
    header.getBoundingClientRect = measure;
    mockRect(input, 40, 10, 100, 24);
    const send = vi.fn(async () => {});
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
    const frame = async () => { await Promise.resolve(); vi.advanceTimersToNextFrame(); };
    const handle = mountMacTitlebarDrag({ send });
    try {
      await frame();
      expect(measure).toHaveBeenCalled();
      measure.mockClear();
      for (const opacity of ["1", ".8", ".7"]) {
        ripple.style.opacity = opacity;
        await frame();
      }
      expect(measure).not.toHaveBeenCalled();
      ripple.style.width = "240px";
      mockRect(input, 60, 10, 100, 24);
      input.style.left = "60px";
      await frame();
      expect(send).toHaveBeenCalledTimes(2);
      for (const change of [
        () => header.classList.add("expanded"),
        () => header.append(document.createElement("button")),
        () => window.dispatchEvent(new Event("resize")),
      ]) {
        measure.mockClear();
        change();
        await frame();
        expect(measure).toHaveBeenCalled();
      }
    } finally {
      handle.dispose();
      vi.useRealTimers();
    }
  });

  it("does not poison the dedup cache when send rejects, allowing subsequent syncs without resizing", async () => {
    document.body.innerHTML = `
      <header class="hist-header" data-tauri-drag-region>
        <span class="hist-title" data-tauri-drag-region>History</span>
      </header>
    `;
    mockRect(document.querySelector(".hist-header")!, 0, 0, 820, 71);
    mockRect(document.querySelector(".hist-title")!, 14, 38, 360, 18);

    const send = vi
      .fn<(...args: [DragRect[]]) => Promise<void>>()
      .mockRejectedValueOnce(new Error("webview not ready"))
      .mockResolvedValue(undefined);

    const handle = mountMacTitlebarDrag({ send });
    expect(send).toHaveBeenCalledTimes(1);

    // Wait for the rejected promise microtask to settle.
    await Promise.resolve();
    await Promise.resolve();

    // Syncing again at the exact same viewport size and rects must retry instead of silently skipping.
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(2);

    await Promise.resolve();
    await Promise.resolve();

    // Once a send resolves cleanly, identical subsequent syncs are deduplicated.
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(2);

    handle.dispose();
  });

  it("forces a fresh sync when native code calls __ahTitlebarDragResync without a viewport resize", async () => {
    document.body.innerHTML = `
      <header class="hist-header" data-tauri-drag-region>
        <span class="hist-title" data-tauri-drag-region>History</span>
      </header>
    `;
    mockRect(document.querySelector(".hist-header")!, 0, 0, 820, 71);
    mockRect(document.querySelector(".hist-title")!, 14, 38, 360, 18);

    const send = vi.fn().mockResolvedValue(undefined);
    const handle = mountMacTitlebarDrag({ send });
    expect(send).toHaveBeenCalledTimes(1);

    await Promise.resolve();
    await Promise.resolve();

    const resync = window.__ahTitlebarDragResync;
    expect(typeof resync).toBe("function");
    resync?.();
    expect(send).toHaveBeenCalledTimes(2);

    handle.dispose();
    expect(window.__ahTitlebarDragResync).toBeUndefined();
  });

  it("resends A when switching A -> B(inFlight) -> A and ignores stale B resolution", async () => {
    document.body.innerHTML = `
      <header class="hist-header" data-tauri-drag-region>
        <span class="hist-title" data-tauri-drag-region>History</span>
        <div class="clear-menu" style="display: none">Menu</div>
      </header>
    `;
    const header = document.querySelector(".hist-header")!;
    const title = document.querySelector(".hist-title")!;
    const menu = document.querySelector<HTMLElement>(".clear-menu")!;
    mockRect(header, 0, 0, 820, 71);
    mockRect(title, 14, 38, 360, 18);
    mockRect(menu, 600, 40, 200, 80);

    const resolvers: Array<() => void> = [];
    const send = vi.fn<(...args: [DragRect[]]) => Promise<void>>(
      () => new Promise<void>((resolve) => { resolvers.push(resolve); }),
    );

    const handle = mountMacTitlebarDrag({ send });
    expect(send).toHaveBeenCalledTimes(1);
    const stateA = send.mock.calls[0][0];
    // Commit A.
    resolvers[0]();
    await Promise.resolve();
    await Promise.resolve();

    // Open menu -> state B (stays inFlight).
    menu.style.display = "block";
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(2);
    const stateB = send.mock.calls[1][0];
    expect(stateB).not.toEqual(stateA);

    // Close menu back to A while B is still inFlight -> must NOT be skipped via committed === A.
    menu.style.display = "none";
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(3);
    expect(send.mock.calls[2][0]).toEqual(stateA);

    // Resolve stale B first, then A.
    resolvers[1]();
    await Promise.resolve();
    await Promise.resolve();
    resolvers[2]();
    await Promise.resolve();
    await Promise.resolve();

    // Now committed must be A (redundant A sync is deduplicated; reopening B triggers a new send).
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(3);

    menu.style.display = "block";
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(4);

    handle.dispose();
  });

  it("ignores out-of-order resolution when a newer send settles before an older send", async () => {
    document.body.innerHTML = `
      <header class="hist-header" data-tauri-drag-region>
        <div class="clear-menu" style="display: none">Menu</div>
      </header>
    `;
    mockRect(document.querySelector(".hist-header")!, 0, 0, 820, 71);
    const menu = document.querySelector<HTMLElement>(".clear-menu")!;
    mockRect(menu, 600, 40, 200, 80);

    const resolvers: Array<() => void> = [];
    const send = vi.fn<(...args: [DragRect[]]) => Promise<void>>(
      () => new Promise<void>((resolve) => { resolvers.push(resolve); }),
    );

    // send1 = A (inFlight)
    const handle = mountMacTitlebarDrag({ send });
    expect(send).toHaveBeenCalledTimes(1);

    // send2 = B (inFlight)
    menu.style.display = "block";
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(2);

    // send2 resolves BEFORE send1.
    resolvers[1]();
    await Promise.resolve();
    await Promise.resolve();

    // Stale send1 resolves afterwards and must not overwrite committed state B.
    resolvers[0]();
    await Promise.resolve();
    await Promise.resolve();

    // Staying at B is deduplicated.
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(2);

    // Switching back to A must send again (proving committed is B, not stale A).
    menu.style.display = "none";
    handle.syncNow();
    expect(send).toHaveBeenCalledTimes(3);

    handle.dispose();
  });
});
