import { computed, ref, type Ref } from "vue";
import {
  agentTaskWorkspaceAdd,
  agentTaskWorkspacePin,
  newTaskProjects,
  newTaskProjectsRefreshed,
} from "../../lib/ipc";
import type { NewTaskProject } from "../../lib/types";
import type { ConsoleHost, RemoteTaskOptions } from "../../lib/desktopV7";
import { displayProjectPath } from "../../lib/projectPath";
import { basename } from "../console/model";

export interface UseNewTaskProjectsDeps {
  lockProject: () => string | null | undefined;
  initialProject: () => string | null | undefined;
  requireProjectPick: () => boolean | undefined;
  targetHost: Ref<string>;
  isRemoteHost: Readonly<Ref<boolean>>;
  availableHosts: Readonly<Ref<ConsoleHost[]>>;
  loaded: Ref<boolean>;
  launching: Ref<boolean>;
  remoteOptionsLoading: Ref<boolean>;
  remoteOptionsError: Ref<string>;
  projectKey: Ref<string>;
  getHostGeneration: () => number;
  isDisposed: () => boolean;
  findHost: (hostId: string) => ConsoleHost | null;
  remoteHostBlock: (host: ConsoleHost | null) => string;
  formatRemoteBlocked: (hostId: string, opts: RemoteTaskOptions) => string;
  formatRemoteLoadError: (hostId: string, err: unknown) => string;
  fetchRemoteOptions: (hostId: string) => Promise<RemoteTaskOptions>;
  hasCancelBlockingDraft: () => boolean;
  onBeforeOpenPalette: () => void;
  setStepDir: (dir: "fwd" | "back" | "") => void;
  emitTargetMeta: (meta: { label: string; path: string }) => void;
  onSameHostProjectSelected: () => void;
  commitTargetHostSwitch: (
    nextHost: string,
    projectPath: string,
    cachedRemoteOpts: RemoteTaskOptions | null,
  ) => void;
  focusComposerWhenReady: () => void;
  emitCancel: () => void;
  t: (key: string, params?: Record<string, unknown>) => string;
}

export function mapRemoteWorkspaces(opts: RemoteTaskOptions): NewTaskProject[] {
  return (opts.workspaces ?? []).map((w) => ({
    path: w.id,
    displayPath: w.path || w.id,
    label: w.label,
    pinned: !!w.pinned,
    source: "workspace",
  }));
}

export function resolveRemoteWorkspaceId(opts: RemoteTaskOptions, candidate: string): string | null {
  if (!candidate) return null;
  const normalized = displayProjectPath(candidate);
  const matched = (opts.workspaces ?? []).find(
    (w) => w.id === candidate || w.path === candidate || (w.path && displayProjectPath(w.path) === normalized),
  );
  return matched?.id ?? null;
}

export function useNewTaskProjects(deps: UseNewTaskProjectsDeps) {
  const {
    targetHost,
    isRemoteHost,
    availableHosts,
    loaded,
    remoteOptionsLoading,
    remoteOptionsError,
    projectKey,
    findHost,
    remoteHostBlock,
    formatRemoteBlocked,
    formatRemoteLoadError,
    fetchRemoteOptions,
    t,
  } = deps;
  const remoteLockedUnmatched = ref(false);
  let paletteBrowseGen = 0;
  let localCatalogVersion = 0;
  const locked = computed(() => !!deps.lockProject());

  // ===== Project & non-destructive ProjectPalette browsing (Scheme C) =====
  const projects = ref<NewTaskProject[]>([]);
  const selectedProject = ref(deps.lockProject() || deps.initialProject() || "");
  const localProjectsLoading = ref(false);

  const paletteOpen = ref(Boolean(deps.requireProjectPick() && !deps.lockProject() && !deps.initialProject()));
  /** True only during the initial neutral project pick before any workspace or draft exists. */
  const paletteIsInitialNeutral = ref(Boolean(deps.requireProjectPick() && !deps.lockProject() && !deps.initialProject()));
  // Palette browsing state is completely separate from committed composer state so browsing
  // another Mac and pressing Esc/Cancel never touches the draft, todo snapshot, skills, or receipt.
  const paletteBrowseHost = ref<string>(targetHost.value);
  const paletteBrowseProjects = ref<NewTaskProject[]>([]);
  const paletteBrowseLoading = ref(false);
  const paletteBrowseError = ref("");
  const paletteBrowseOptions = ref<{ hostId: string; options: RemoteTaskOptions } | null>(null);
  const pinningPaths = ref<string[]>([]);

  const lockedPath = computed(() => displayProjectPath(deps.lockProject() ?? ""));
  const selectedProjectEntry = computed(() =>
    projects.value.find((p) => p.path === selectedProject.value) ?? null,
  );
  const displaySelectedPath = computed(() => {
    if (locked.value && !remoteLockedUnmatched.value) return lockedPath.value;
    if (!selectedProject.value) return "";
    return displayProjectPath(selectedProjectEntry.value?.displayPath || selectedProject.value);
  });
  const displayProjectLabel = computed(() => {
    if (locked.value && !remoteLockedUnmatched.value) return basename(lockedPath.value);
    if (!selectedProject.value) return t("newTask.noProjectSelected");
    return selectedProjectEntry.value?.label || basename(displaySelectedPath.value);
  });
  const canChangeProject = computed(() => !locked.value || remoteLockedUnmatched.value);

  const browsingCommittedHost = computed(() => paletteBrowseHost.value === targetHost.value);
  const paletteHosts = computed<ConsoleHost[]>(() =>
    remoteLockedUnmatched.value ? [] : availableHosts.value,
  );
  const paletteDisplayedProjects = computed<readonly NewTaskProject[]>(() =>
    browsingCommittedHost.value ? projects.value : paletteBrowseProjects.value,
  );
  const paletteLoading = computed(() =>
    browsingCommittedHost.value
      ? !loaded.value || localProjectsLoading.value || remoteOptionsLoading.value
      : paletteBrowseLoading.value,
  );
  const paletteError = computed(() => {
    const hostId = paletteBrowseHost.value;
    if (hostId === "local") return "";
    return remoteHostBlock(findHost(hostId)) || (browsingCommittedHost.value ? remoteOptionsError.value : paletteBrowseError.value);
  });

  /** Keep an explicit local preselected project present even when it is not in the workspace index. */
  function applyProjects(list: NewTaskProject[]): void {
    if (
      !isRemoteHost.value &&
      selectedProject.value &&
      !list.some((p) => p.path === selectedProject.value)
    ) {
      list = list.concat({
        path: selectedProject.value,
        label: basename(selectedProject.value),
        pinned: false,
        source: "todos",
      });
    }
    projects.value = list;
    if (
      !selectedProject.value &&
      !deps.requireProjectPick() &&
      !paletteOpen.value &&
      !remoteLockedUnmatched.value
    ) {
      selectedProject.value = list[0]?.path ?? "";
    }
  }

  async function loadLocalProjects(gen: number): Promise<void> {
    localProjectsLoading.value = true;
    try {
      if (!locked.value) {
        const cachedVer = ++localCatalogVersion;
        const cached = await newTaskProjects();
        if (gen !== deps.getHostGeneration()) return;
        if (cachedVer === localCatalogVersion) applyProjects(cached);
        // A cold workspace index can be empty until the scan finishes. Keep a usable selection
        // visible during a background scan, and wait for it only when there is nothing to show.
        if (!loaded.value || !projects.value.length) {
          const scanVer = ++localCatalogVersion;
          const scan = newTaskProjectsRefreshed().then((list) => {
            if (gen === deps.getHostGeneration() && scanVer === localCatalogVersion) applyProjects(list);
          }).catch((err) => console.warn("new-task projects refresh failed", err));
          if (!projects.value.length) await scan;
        }
      }
    } catch (err) {
      console.warn("new-task init load failed", err);
    } finally {
      if (gen === deps.getHostGeneration()) localProjectsLoading.value = false;
    }
  }

  function applyRemoteProjects(opts: RemoteTaskOptions, explicitProject?: string): void {
    const mapped = mapRemoteWorkspaces(opts);
    if (!locked.value) {
      const candidate = explicitProject ?? selectedProject.value;
      if (candidate) {
        const resolved = resolveRemoteWorkspaceId(opts, candidate);
        if (resolved) {
          selectedProject.value = resolved;
        } else {
          // Explicit path is not in Origin's workspace catalog: require a valid workspace pick.
          selectedProject.value = "";
          paletteBrowseHost.value = targetHost.value;
          paletteOpen.value = true;
        }
      }
      applyProjects(mapped);
    } else if (deps.lockProject()) {
      // Once a locked remote path fell back to a manual replacement, never silently jump back to
      // the original locked path on refresh; require explicit reselection if the replacement vanishes.
      const resolved = remoteLockedUnmatched.value
        ? (explicitProject ? resolveRemoteWorkspaceId(opts, explicitProject) : null)
        : ((explicitProject ? resolveRemoteWorkspaceId(opts, explicitProject) : null) ??
            resolveRemoteWorkspaceId(opts, deps.lockProject()!));
      if (resolved) {
        selectedProject.value = resolved;
        projects.value = mapped;
      } else {
        remoteLockedUnmatched.value = true;
        selectedProject.value = "";
        paletteBrowseHost.value = targetHost.value;
        paletteOpen.value = true;
        applyProjects(mapped);
      }
    }
  }

  function openPalette(): void {
    if (!canChangeProject.value || deps.launching.value) return;
    deps.onBeforeOpenPalette();
    deps.setStepDir("back");
    paletteBrowseGen += 1;
    paletteBrowseHost.value = targetHost.value;
    paletteBrowseProjects.value = [];
    paletteBrowseLoading.value = false;
    paletteBrowseError.value = "";
    paletteBrowseOptions.value = null;
    paletteOpen.value = true;
  }

  async function browseHostCatalog(hostId: string): Promise<void> {
    const gen = ++paletteBrowseGen;
    paletteBrowseHost.value = hostId;
    paletteBrowseProjects.value = [];
    paletteBrowseError.value = "";
    paletteBrowseOptions.value = null;

    if (hostId === targetHost.value) {
      paletteBrowseLoading.value = false;
      return;
    }

    paletteBrowseLoading.value = true;
    try {
      if (hostId === "local") {
        const cachedVer = ++localCatalogVersion;
        const cached = await newTaskProjects();
        if (gen !== paletteBrowseGen) return;
        if (cachedVer === localCatalogVersion) paletteBrowseProjects.value = cached;
        if (!cached.length) {
          const scanVer = ++localCatalogVersion;
          const refreshed = await newTaskProjectsRefreshed();
          if (gen !== paletteBrowseGen) return;
          if (scanVer === localCatalogVersion) paletteBrowseProjects.value = refreshed;
        } else {
          const scanVer = ++localCatalogVersion;
          void newTaskProjectsRefreshed()
            .then((list) => {
              if (gen === paletteBrowseGen && scanVer === localCatalogVersion) {
                paletteBrowseProjects.value = list;
              }
            })
            .catch(() => {});
        }
      } else {
        const opts = await fetchRemoteOptions(hostId);
        if (gen !== paletteBrowseGen) return;
        const blocked = formatRemoteBlocked(hostId, opts);
        if (blocked) {
          paletteBrowseError.value = blocked;
          return;
        }
        paletteBrowseOptions.value = { hostId, options: opts };
        paletteBrowseProjects.value = mapRemoteWorkspaces(opts);
      }
    } catch (err) {
      if (gen !== paletteBrowseGen) return;
      paletteBrowseError.value = formatRemoteLoadError(hostId, err);
    } finally {
      if (gen === paletteBrowseGen) paletteBrowseLoading.value = false;
    }
  }

  function onPaletteSelectHost(hostId: string): void {
    if (hostId === paletteBrowseHost.value) return;
    void browseHostCatalog(hostId);
  }

  async function onPaletteTogglePin(project: NewTaskProject): Promise<void> {
    if (paletteBrowseHost.value !== "local" || !project.path) return;
    if (pinningPaths.value.includes(project.path)) return;
    pinningPaths.value = [...pinningPaths.value, project.path];
    try {
      const nextPinned = !project.pinned;
      let canonicalPath = project.path;
      if (nextPinned) {
        if (project.source !== "workspace") {
          // Todo-only or synthetic entries may be unindexed, hidden, or symlink aliases:
          // add/unhide first and pin the returned canonical path.
          const added = await agentTaskWorkspaceAdd(project.path);
          if (added?.path) canonicalPath = added.path;
          await agentTaskWorkspacePin(canonicalPath, true);
        } else {
          try {
            await agentTaskWorkspacePin(project.path, true);
          } catch (err) {
            if (!String(err).includes("workspace not found")) throw err;
            const added = await agentTaskWorkspaceAdd(project.path);
            if (added?.path) canonicalPath = added.path;
            await agentTaskWorkspacePin(canonicalPath, true);
          }
        }
      } else {
        await agentTaskWorkspacePin(project.path, false);
      }
      if (!isRemoteHost.value && selectedProject.value === project.path && canonicalPath !== project.path) {
        selectedProject.value = canonicalPath;
      }
      // Bump the shared local-catalog revision after the mutation so stale refreshes and
      // out-of-order reloads from concurrent pins can never overwrite newer disk state.
      const reloadVer = ++localCatalogVersion;
      const updated = await newTaskProjects();
      if (deps.isDisposed() || reloadVer !== localCatalogVersion) return;
      if (targetHost.value === "local") {
        applyProjects(updated);
      } else if (paletteOpen.value && paletteBrowseHost.value === "local") {
        paletteBrowseProjects.value = updated;
      }
    } catch (err) {
      console.warn("new-task workspace pin toggle failed", err);
    } finally {
      pinningPaths.value = pinningPaths.value.filter((path) => path !== project.path);
    }
  }

  function onPaletteSelectProject(projectPath: string): void {
    const nextHost = paletteBrowseHost.value;
    const cachedRemoteOpts =
      paletteBrowseOptions.value?.hostId === nextHost ? paletteBrowseOptions.value.options : null;
    deps.setStepDir("fwd");
    paletteBrowseGen += 1;
    paletteOpen.value = false;
    paletteIsInitialNeutral.value = false;

    if (nextHost === targetHost.value) {
      const changed = selectedProject.value !== projectPath;
      selectedProject.value = projectPath;
      if (remoteLockedUnmatched.value) {
        const entry = projects.value.find((p) => p.path === projectPath);
        const path = entry?.displayPath || projectPath;
        deps.emitTargetMeta({
          label: entry?.label || basename(displayProjectPath(path)),
          path,
        });
      }
      if (changed || !projectKey.value) {
        deps.onSameHostProjectSelected();
      }
      deps.focusComposerWhenReady();
      return;
    }

    // Commit host + project atomically: clear kind & project BEFORE changing targetHost so
    // useTaskSkills's synchronous watcher never sends the previous Mac's workspace path to the new Mac.
    deps.commitTargetHostSwitch(nextHost, projectPath, cachedRemoteOpts);
    deps.focusComposerWhenReady();
  }

  function onPaletteCancel(): void {
    paletteBrowseGen += 1;
    paletteOpen.value = false;
    paletteBrowseHost.value = targetHost.value;
    paletteBrowseProjects.value = [];
    paletteBrowseLoading.value = false;
    paletteBrowseError.value = "";
    paletteBrowseOptions.value = null;
    const hasDraft = deps.hasCancelBlockingDraft();
    if (!selectedProject.value && paletteIsInitialNeutral.value && !hasDraft) {
      deps.emitCancel();
      return;
    }
    deps.setStepDir("fwd");
    deps.focusComposerWhenReady();
  }

  function applyPreselectProject(project: string, changedHost: boolean, canApplyImmediately: boolean): void {
    paletteBrowseGen += 1;
    paletteOpen.value = false;
    paletteIsInitialNeutral.value = false;
    selectedProject.value = project;
    if (!changedHost && canApplyImmediately) {
      applyProjects(projects.value);
    }
  }

  function invalidatePaletteBrowse(): void {
    paletteBrowseGen++;
  }

  return {
    locked,
    projects,
    selectedProject,
    localProjectsLoading,
    remoteLockedUnmatched,
    paletteOpen,
    paletteIsInitialNeutral,
    paletteBrowseHost,
    paletteBrowseProjects,
    paletteBrowseLoading,
    paletteBrowseError,
    paletteBrowseOptions,
    pinningPaths,
    lockedPath,
    selectedProjectEntry,
    displaySelectedPath,
    displayProjectLabel,
    canChangeProject,
    browsingCommittedHost,
    paletteHosts,
    paletteDisplayedProjects,
    paletteLoading,
    paletteError,
    applyProjects,
    loadLocalProjects,
    applyRemoteProjects,
    openPalette,
    browseHostCatalog,
    onPaletteSelectHost,
    onPaletteTogglePin,
    onPaletteSelectProject,
    onPaletteCancel,
    applyPreselectProject,
    invalidatePaletteBrowse,
  };
}
