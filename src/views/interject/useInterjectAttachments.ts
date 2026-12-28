import { computed, ref, watch, type Ref } from "vue";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { fileToDataUrl } from "../../lib/theme";
import { IMAGE_FILE_EXT, useLocalImageUrls } from "../../lib/localImageUrls";
import type { ImageAttachment, InterjectAttachment } from "../../lib/types";

interface PathDraft {
  key?: string;
  path: string;
  name: string;
  isImage: boolean;
  available: boolean;
}

interface PastedDraft {
  key: string;
  sha256?: string;
  image: ImageAttachment;
}

function contentDigest(value: string): string {
  // Deterministic synchronous 128-bit digest across the entire payload so retries detect any change
  // without introducing extra async hops in clipboard paste handling.
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b9;
  let h3 = 0x85ebca6b;
  let h4 = 0xc2b2ae35;
  for (let i = 0; i < value.length; i++) {
    const ch = value.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 0x01000193);
    h2 = Math.imul(h2 ^ (ch + i), 0x85ebca6b);
    h3 = Math.imul(h3 ^ (ch ^ (i << 5)), 0xc2b2ae35);
    h4 = Math.imul(h4 ^ (ch + (i >>> 3)), 0x27d4eb2f);
  }
  return [h1, h2, h3, h4]
    .map((part) => (part >>> 0).toString(16).padStart(8, "0"))
    .join("");
}

function fileName(path: string): string {
  return path.replace(/\\/g, "/").split("/").pop() || path;
}

export interface AttachmentDraft {
  paths: PathDraft[];
  pasted: PastedDraft[];
  pastedSequence: number;
}

export interface AttachmentDraftOptions {
  /** Optional cap on total attachments (`paths.length + pasted.length`). */
  maxCount?: () => number | null;
  /** Optional byte cap on each clipboard pasted image. */
  maxPastedImageBytes?: () => number | null;
  /** Optional custom message when `maxCount` would be exceeded. */
  limitMessage?: (limit: number) => string;
  /** Optional custom message when a pasted image exceeds `maxPastedImageBytes`. */
  imageTooLargeMessage?: () => string;
}

export function useInterjectAttachments(
  draft: Readonly<Ref<AttachmentDraft>> = ref({ paths: [], pasted: [], pastedSequence: 0 }),
  options: AttachmentDraftOptions = {},
) {
  const paths = computed(() => draft.value.paths);
  const pasted = computed(() => draft.value.pasted);
  const owner = ref(0);
  const previews = useLocalImageUrls(
    computed(() => paths.value.filter(item => item.isImage && item.available).map(item => item.path)),
    { owner, thumbnail: true },
  );
  const thumbnails = previews.urls;
  const error = ref("");
  const busy = ref(false);
  let generation = 0;
  let activeReads = 0;

  watch(draft, () => {
    generation++;
    activeReads = 0;
    busy.value = false;
    error.value = "";
  });

  function maxCount(): number | null {
    const value = options.maxCount?.();
    return typeof value === "number" && value > 0 ? value : null;
  }

  function limitError(limit: number): string {
    return options.limitMessage?.(limit) ?? `At most ${limit} attachments are allowed.`;
  }

  function reset(initial: InterjectAttachment[] = []): void {
    generation++;
    activeReads = 0;
    busy.value = false;
    owner.value++;
    draft.value.paths = initial.map((attachment) => ({
      key: `path-${++draft.value.pastedSequence}`,
      path: attachment.path,
      name: attachment.name || fileName(attachment.path),
      isImage: attachment.isImage,
      available: attachment.available,
    }));
    draft.value.pasted = [];
    error.value = "";
  }

  function appendPaths(values: string[]): void {
    const limit = maxCount();
    const known = new Set(paths.value.map((item) => item.path));
    let exceeded = false;
    for (const path of values) {
      if (!path || known.has(path)) continue;
      if (limit !== null && paths.value.length + pasted.value.length >= limit) {
        exceeded = true;
        continue;
      }
      known.add(path);
      const item: PathDraft = {
        key: `path-${++draft.value.pastedSequence}`,
        path,
        name: fileName(path),
        isImage: IMAGE_FILE_EXT.test(path),
        available: true,
      };
      paths.value.push(item);
    }
    error.value = exceeded && limit !== null ? limitError(limit) : "";
  }

  async function chooseFiles(): Promise<void> {
    const gen = generation;
    const target = draft.value;
    try {
      const result = await openDialog({ multiple: true, directory: false });
      if (gen !== generation || draft.value !== target) return;
      appendPaths(Array.isArray(result) ? result : result ? [result] : []);
    } catch (cause) {
      if (gen !== generation || draft.value !== target) return;
      error.value = String(cause);
    }
  }

  async function addPastedFiles(files: File[]): Promise<void> {
    const images = files.filter((file) => file.type.startsWith("image/"));
    if (!images.length) return;
    const limit = maxCount();
    if (limit !== null && paths.value.length + pasted.value.length + images.length > limit) {
      error.value = limitError(limit);
      return;
    }
    const maxBytes = options.maxPastedImageBytes?.() ?? null;
    if (maxBytes !== null && images.some((file) => file.size > maxBytes)) {
      error.value = options.imageTooLargeMessage?.() ?? "A pasted image is too large.";
      return;
    }
    const gen = generation;
    const target = draft.value;
    activeReads++;
    busy.value = true;
    try {
      const pastedAt = Date.now();
      const next = await Promise.all(
        images.map(async (file, index) => {
          const data = await fileToDataUrl(file);
          return {
            sha256: contentDigest(data),
            image: {
              data,
              mediaType: file.type || "image/png",
              filename: file.name || `pasted-image-${pastedAt}-${index + 1}.png`,
            },
          };
        }),
      );
      if (gen !== generation || draft.value !== target) return;
      const currentLimit = maxCount();
      if (
        currentLimit !== null &&
        target.paths.length + target.pasted.length + next.length > currentLimit
      ) {
        error.value = limitError(currentLimit);
        return;
      }
      target.pasted.push(
        ...next.map((entry) => ({
          key: `pasted-${++target.pastedSequence}`,
          sha256: entry.sha256,
          image: entry.image,
        })),
      );
      error.value = "";
    } catch (cause) {
      if (gen !== generation || draft.value !== target) return;
      error.value = String(cause);
    } finally {
      if (gen === generation && draft.value === target) {
        activeReads = Math.max(0, activeReads - 1);
        busy.value = activeReads > 0;
      }
    }
  }

  async function onPaste(event: ClipboardEvent): Promise<boolean> {
    const items = event.clipboardData?.items;
    if (!items) return false;
    const files: File[] = [];
    for (let index = 0; index < items.length; index++) {
      const item = items[index];
      if (item.kind !== "file" || !item.type.startsWith("image/")) continue;
      const file = item.getAsFile();
      if (file) files.push(file);
    }
    if (!files.length) return false;
    event.preventDefault();
    await addPastedFiles(files);
    return true;
  }

  function removePath(path: string): void {
    const index = paths.value.findIndex((item) => item.path === path);
    if (index >= 0) paths.value.splice(index, 1);
  }

  const composerImages = computed(() => [
    ...paths.value.flatMap((item) => {
      const data = thumbnails.value[item.path];
      return data
        ? [{ key: `file:${item.path}`, data, lazy: true, filename: item.name, sourcePath: item.path }]
        : [];
    }),
    ...pasted.value.map((item) => ({
      key: item.key,
      data: item.image.data,
      filename: item.image.filename,
      pastedKey: item.key,
    })),
  ]);

  const composerFiles = computed(() =>
    paths.value
      .filter((item) => !thumbnails.value[item.path])
      .map((item) => ({
        key: item.path,
        path: item.path,
        name: item.name,
        available: item.available,
      })),
  );

  function removeComposerImage(index: number): void {
    const item = composerImages.value[index];
    if (!item) return;
    if ("sourcePath" in item && item.sourcePath) {
      removePath(item.sourcePath);
      return;
    }
    if ("pastedKey" in item && item.pastedKey) {
      const pastedIndex = pasted.value.findIndex((candidate) => candidate.key === item.pastedKey);
      if (pastedIndex >= 0) pasted.value.splice(pastedIndex, 1);
    }
  }

  function onComposerImageError(index: number, event?: Event): void {
    const item = composerImages.value[index];
    if (item && "sourcePath" in item) previews.fail(item.sourcePath, event);
  }

  function removeComposerFile(index: number): void {
    const item = composerFiles.value[index];
    if (item) removePath(item.path);
  }

  const hasAttachments = computed(() => paths.value.length > 0 || pasted.value.length > 0);
  const attachmentCount = computed(() => paths.value.length + pasted.value.length);

  return {
    error,
    busy,
    composerImages,
    composerFiles,
    filePaths: computed(() => paths.value.map((item) => item.path)),
    pathEntries: computed(() => paths.value.map((item) => ({ key: item.key ?? "", path: item.path }))),
    pastedImages: computed(() => pasted.value.map((item) => item.image)),
    pastedEntries: computed(() =>
      pasted.value.map((item) => ({
        key: item.key,
        sha256: item.sha256 ?? contentDigest(item.image.data),
        image: item.image,
      })),
    ),
    hasAttachments,
    attachmentCount,
    reset,
    appendPaths,
    chooseFiles,
    onPaste,
    removeComposerImage,
    removeComposerFile,
    onComposerImageError,
  };
}
