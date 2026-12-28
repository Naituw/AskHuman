import { flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { effectScope, ref, type EffectScope } from "vue";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

const mocks = vi.hoisted(() => ({
  readImageDataUrl: vi.fn(),
  localImageCreateScope: vi.fn(async () => "interject-scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
}));

vi.mock("../../lib/ipc", () => mocks);
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

import { useInterjectAttachments } from "./useInterjectAttachments";

describe("useInterjectAttachments", () => {
  let scopes: EffectScope[];
  function createState() {
    const scope = effectScope();
    scopes.push(scope);
    return scope.run(() => useInterjectAttachments())!;
  }
  beforeEach(() => {
    scopes = [];
    vi.clearAllMocks();
    mocks.readImageDataUrl.mockReset();
    mocks.readImageDataUrl.mockResolvedValue("data:image/png;base64,aGVsbG8=");
  });
  afterEach(async () => {
    scopes.forEach(scope => scope.stop());
    await flushPromises();
  });

  it("prefills referenced files, previews images, and deduplicates paths", async () => {
    const state = createState();
    state.reset([
      {
        path: "/tmp/a.png",
        name: "a.png",
        size: 5,
        isImage: true,
        available: true,
      },
      {
        path: "/tmp/readme.md",
        name: "readme.md",
        size: 9,
        isImage: false,
        available: true,
      },
    ]);
    await flushPromises();

    expect(state.attachmentCount.value).toBe(2);
    expect(state.composerImages.value).toHaveLength(1);
    expect(state.composerImages.value[0].data).toBe("askhuman-image://localhost//tmp/a.png");
    expect(mocks.readImageDataUrl).not.toHaveBeenCalled();
    expect(state.composerFiles.value.map((file) => file.path)).toEqual(["/tmp/readme.md"]);

    state.appendPaths(["/tmp/readme.md", "/tmp/notes.txt"]);
    expect(state.filePaths.value).toEqual(["/tmp/a.png", "/tmp/readme.md", "/tmp/notes.txt"]);
  });

  it("requests thumbnails for supported image paths and keeps the originals for submission", async () => {
    const state = createState();
    const paths = ["a.HEIC", "b.heif", "c.tiff", "d.ico", "e.avif", "f.tga", "g.pnm", "h.icns", "i.ppm", "j.pgm", "k.pbm", "l.PAM"];
    state.appendPaths(paths);
    await flushPromises();
    expect(state.composerImages.value).toHaveLength(paths.length);
    expect(state.filePaths.value).toEqual(paths);
    for (const path of paths) {
      expect(mocks.localImagePrepare).toHaveBeenCalledWith("interject-scope", path, undefined, undefined, true);
    }
  });

  it("keeps unavailable references visible and removable", () => {
    const state = createState();
    state.reset([
      {
        path: "/tmp/gone.pdf",
        name: "gone.pdf",
        size: 12,
        isImage: false,
        available: false,
      },
    ]);

    expect(state.composerFiles.value[0].available).toBe(false);
    state.removeComposerFile(0);
    expect(state.hasAttachments.value).toBe(false);
  });

  it("keeps the original path after a decode failure and releases reset resources", async () => {
    const state = createState();
    state.appendPaths(["/tmp/a.png"]);
    await flushPromises();
    state.onComposerImageError(0);
    await flushPromises();
    expect(state.composerImages.value).toHaveLength(0);
    expect(state.composerFiles.value[0].path).toBe("/tmp/a.png");
    expect(state.filePaths.value).toEqual(["/tmp/a.png"]);
    expect(state.pastedImages.value).toEqual([]);
    expect(mocks.localImageReleaseAsset).toHaveBeenCalledWith("interject-scope", "/tmp/a.png");
    state.reset();
    await flushPromises();
    expect(mocks.localImageReleaseScope).toHaveBeenCalledWith("interject-scope");
    expect(state.hasAttachments.value).toBe(false);
  });

  it("enforces optional attachment count and pasted image byte limits", async () => {
    const scope = effectScope();
    scopes.push(scope);
    const state = scope.run(() =>
      useInterjectAttachments(undefined, {
        maxCount: () => 2,
        maxPastedImageBytes: () => 4,
        limitMessage: (n) => `limit:${n}`,
        imageTooLargeMessage: () => "too-big",
      }),
    )!;
    state.appendPaths(["/a.txt", "/b.txt", "/c.txt"]);
    expect(state.filePaths.value).toEqual(["/a.txt", "/b.txt"]);
    expect(state.error.value).toBe("limit:2");

    state.removeComposerFile(1);
    expect(state.filePaths.value).toEqual(["/a.txt"]);
    const big = new File(["12345"], "big.png", { type: "image/png" });
    const pasteEvent = new Event("paste", { cancelable: true }) as ClipboardEvent;
    Object.defineProperty(pasteEvent, "clipboardData", {
      value: { items: [{ kind: "file", type: "image/png", getAsFile: () => big }] },
    });
    await state.onPaste(pasteEvent);
    expect(state.error.value).toBe("too-big");
    expect(state.pastedImages.value).toHaveLength(0);
  });

  it("discards pending picker and paste results after reset and rotates keys on re-add", async () => {
    const scope = effectScope();
    scopes.push(scope);
    const draft = ref({ paths: [], pasted: [], pastedSequence: 0 });
    const state = scope.run(() => useInterjectAttachments(draft))!;

    let resolveDialog!: (value: string[] | null) => void;
    vi.mocked(openDialog).mockReturnValueOnce(
      new Promise<string[] | null>((resolve) => {
        resolveDialog = resolve;
      }),
    );
    const choosing = state.chooseFiles();
    state.reset();
    resolveDialog(["/stale/file.txt"]);
    await choosing;
    expect(state.filePaths.value).toEqual([]);

    state.appendPaths(["/tmp/reused.txt"]);
    const firstKey = state.pathEntries.value[0]?.key;
    state.removeComposerFile(0);
    state.appendPaths(["/tmp/reused.txt"]);
    const secondKey = state.pathEntries.value[0]?.key;
    expect(firstKey).toBeTruthy();
    expect(secondKey).toBeTruthy();
    expect(secondKey).not.toBe(firstKey);
  });
});
