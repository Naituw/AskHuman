import { ref, watch, type Ref } from "vue";
import type { AgentKind } from "../../lib/types";
import type { RemoteTaskStatus } from "../../lib/desktopV7";
import type { LaunchProgressOutcome, LaunchProgressStep } from "./TaskLaunchProgress.vue";

export interface LaunchProgressModel {
  agentKind: AgentKind;
  agentLabel: string;
  projectName: string;
  hostLabel: string;
  modelSummary: string;
  prompt: string;
  steps: LaunchProgressStep[];
  outcome: LaunchProgressOutcome;
  errorMessage: string;
  canRetry: boolean;
  canEdit: boolean;
  handoff: {
    hostId: string;
    agentKey: string | null;
    opId: string | null;
    projectPath: string;
  };
}

export const LAUNCH_HANDOFF_BEAT_MS = 500;
export const LOCAL_MATCH_TIMEOUT_MS = 60_000;

export interface LaunchProgressInit {
  agentKind: AgentKind;
  agentLabel: string;
  projectName: string;
  hostLabel: string;
  modelSummary: string;
  prompt: string;
  isRemote: boolean;
  hostId: string;
  projectPath: string;
}

export interface UseNewTaskProgressDeps {
  isRemoteHost: Readonly<Ref<boolean>>;
  desktopRoute: Readonly<Ref<boolean>>;
  launchMatchedKey: () => string | null | undefined;
  isDisposed: () => boolean;
  cancelActiveCreateWaiter: () => void;
  setStepDir: (dir: "fwd" | "back" | "") => void;
  focusComposerWhenReady: () => void;
  onRetryLaunch: () => void;
  emitLaunched: (
    targetHost: string,
    agentKey: string | null,
    launchOpId: string | null,
    projectPath: string,
  ) => void;
  t: (key: string, params?: Record<string, unknown>) => string;
}

export function useNewTaskProgress(deps: UseNewTaskProgressDeps) {
  const { isRemoteHost, desktopRoute, t } = deps;
  const progressState = ref<LaunchProgressModel | null>(null);
  let launchAttemptGen = 0;
  let stepStartedAtMs = 0;
  let handoffTimer: number | null = null;
  let localUnmatchedTimer: number | null = null;

  function clearProgressTimers(): void {
    if (handoffTimer !== null) {
      window.clearTimeout(handoffTimer);
      handoffTimer = null;
    }
    if (localUnmatchedTimer !== null) {
      window.clearTimeout(localUnmatchedTimer);
      localUnmatchedTimer = null;
    }
  }

  function formatElapsed(ms: number): string {
    const secs = Math.max(0.1, ms / 1000);
    return `${secs.toFixed(1)}s`;
  }

  function resolveLaunchRouteTitle(kind: AgentKind, launchTarget?: string | null): string {
    if (launchTarget === "terminal") return t("newTask.progress.routeTerminal");
    if (launchTarget === "desktop") {
      if (kind === "codex") return t("newTask.progress.routeCodexDesktop");
      if (kind === "cursor") return t("newTask.progress.routeCursorAgents");
      if (kind === "antigravity") return t("newTask.progress.routeAntigravityApp");
      if (kind === "dsh") return t("newTask.progress.routeConnectedHarness");
    }
    if (!isRemoteHost.value) {
      if (desktopRoute.value) {
        if (kind === "codex") return t("newTask.progress.routeCodexDesktop");
        if (kind === "cursor") return t("newTask.progress.routeCursorAgents");
        if (kind === "antigravity") return t("newTask.progress.routeAntigravityApp");
        if (kind === "dsh") return t("newTask.progress.routeConnectedHarness");
      }
      return t("newTask.progress.routeTerminal");
    }
    return t("newTask.progress.routeGeneric");
  }

  function markStepDone(stepId: string, recordElapsed = true): void {
    const model = progressState.value;
    if (!model) return;
    const step = model.steps.find((item) => item.id === stepId);
    if (!step || step.state === "done") return;
    step.state = "done";
    if (recordElapsed) {
      step.elapsedText = formatElapsed(Date.now() - stepStartedAtMs);
    }
    stepStartedAtMs = Date.now();
  }

  function setStepRunning(stepId: string, label?: string): void {
    const model = progressState.value;
    if (!model) return;
    const step = model.steps.find((item) => item.id === stepId);
    if (!step) return;
    if (label) step.label = label;
    if (step.state !== "done" && step.state !== "failed") {
      if (step.state !== "running") stepStartedAtMs = Date.now();
      step.state = "running";
    }
  }

  function failActiveProgressStep(
    message: string,
    canRetry = true,
    canEdit = true,
    outcome: "err" | "unknown" = "err",
  ): void {
    const model = progressState.value;
    if (!model) return;
    const runningStep =
      model.steps.find((item) => item.state === "running") ??
      model.steps.find((item) => item.state === "waiting") ??
      model.steps[model.steps.length - 1];
    if (runningStep) runningStep.state = "failed";
    model.outcome = outcome;
    model.errorMessage = message;
    model.canRetry = canRetry;
    model.canEdit = canEdit;
  }

  function completeProgressAndHandoff(
    gen: number,
    override?: Partial<LaunchProgressModel["handoff"]>,
  ): void {
    if (deps.isDisposed() || gen !== launchAttemptGen) return;
    const model = progressState.value;
    if (!model || model.outcome !== "running") return;
    clearProgressTimers();
    for (const step of model.steps) {
      if (step.state !== "done") {
        step.state = "done";
        step.elapsedText = formatElapsed(Date.now() - stepStartedAtMs);
      }
    }
    if (override?.agentKey !== undefined) model.handoff.agentKey = override.agentKey;
    if (override?.opId !== undefined) model.handoff.opId = override.opId;
    model.outcome = "ok";
    const payload = { ...model.handoff };
    handoffTimer = window.setTimeout(() => {
      handoffTimer = null;
      if (deps.isDisposed() || gen !== launchAttemptGen) return;
      deps.emitLaunched(payload.hostId, payload.agentKey, payload.opId, payload.projectPath);
    }, LAUNCH_HANDOFF_BEAT_MS);
  }

  watch(
    deps.launchMatchedKey,
    (matchedKey) => {
      if (!matchedKey || !progressState.value || progressState.value.outcome !== "running") return;
      const waitStep = progressState.value.steps.find((item) => item.id === "wait");
      if (waitStep && waitStep.state === "running") {
        // Cancel only the active create waiter cleanly so its 65s timer is cleared without touching unrelated RPCs.
        deps.cancelActiveCreateWaiter();
        completeProgressAndHandoff(launchAttemptGen);
      }
    },
  );

  function beginLaunchAttempt(init?: LaunchProgressInit): number {
    const attemptGen = ++launchAttemptGen;
    clearProgressTimers();
    if (init) {
      const { agentKind: kind, agentLabel } = init;
      stepStartedAtMs = Date.now();
      deps.setStepDir("fwd");
      progressState.value = {
        agentKind: kind,
        agentLabel,
        projectName: init.projectName,
        hostLabel: init.hostLabel,
        modelSummary: init.modelSummary,
        prompt: init.prompt,
        steps: init.isRemote
          ? [
              {
                id: "send",
                label: t("newTask.progress.sendingTo", { mac: init.hostLabel }),
                state: "running",
              },
              {
                id: "create",
                label: resolveLaunchRouteTitle(kind, null),
                state: "waiting",
              },
              {
                id: "wait",
                label: t("newTask.progress.waitingSession"),
                state: "waiting",
              },
            ]
          : [
              {
                id: "create",
                label: resolveLaunchRouteTitle(kind, null),
                state: "running",
              },
              {
                id: "wait",
                label: t("newTask.progress.waitingSession"),
                state: "waiting",
              },
            ],
        outcome: "running",
        errorMessage: "",
        canRetry: true,
        canEdit: true,
        handoff: {
          hostId: init.hostId,
          agentKey: null,
          opId: null,
          projectPath: init.projectPath,
        },
      };
    }
    return attemptGen;
  }

  function handleRemoteStage(
    gen: number,
    kind: AgentKind,
    raw: Record<string, unknown>,
    onLaunchedStage: (agentKey: string | null) => void,
  ): void {
    if (deps.isDisposed() || gen !== launchAttemptGen || !progressState.value) return;
    const s = raw as unknown as RemoteTaskStatus;
    const routeLabel = s.launchTarget
      ? resolveLaunchRouteTitle(kind, s.launchTarget)
      : undefined;
    if (s.stage === "accepted") {
      markStepDone("send");
      setStepRunning("create", routeLabel);
    } else if (s.stage === "launching") {
      markStepDone("send");
      setStepRunning("create", routeLabel);
    } else if (s.stage === "launched") {
      markStepDone("send", false);
      if (routeLabel) {
        const createStep = progressState.value.steps.find((item) => item.id === "create");
        if (createStep) createStep.label = routeLabel;
      }
      markStepDone("create");
      setStepRunning("wait");
      onLaunchedStage(s.agentKey ?? null);
    }
  }

  function markProgressUnmatched(gen: number, finishPreviousSteps = false): boolean {
    if (gen !== launchAttemptGen || !progressState.value) return false;
    if (finishPreviousSteps) {
      markStepDone("send", false);
      markStepDone("create", false);
    }
    const waitStep = progressState.value.steps.find((item) => item.id === "wait");
    if (waitStep) waitStep.state = "failed";
    progressState.value.outcome = "unmatched";
    progressState.value.errorMessage = deps.t("newTask.progress.unmatchedBody");
    return true;
  }

  function failAttemptStep(
    gen: number,
    message: string,
    canRetry = true,
    canEdit = true,
    outcome: "err" | "unknown" = "err",
  ): void {
    if (gen === launchAttemptGen) {
      failActiveProgressStep(message, canRetry, canEdit, outcome);
    }
  }

  function enterLocalMatchWait(gen: number, opId: string, emitTracking: () => void): void {
    if (deps.isDisposed() || gen !== launchAttemptGen || !progressState.value) return;
    markStepDone("create");
    setStepRunning("wait");
    progressState.value.handoff.opId = opId;
    emitTracking();
    if (deps.launchMatchedKey()) {
      completeProgressAndHandoff(gen);
      return;
    }
    localUnmatchedTimer = window.setTimeout(() => {
      localUnmatchedTimer = null;
      if (deps.isDisposed() || gen !== launchAttemptGen || !progressState.value) return;
      if (progressState.value.outcome !== "running") return;
      const waitStep = progressState.value.steps.find((item) => item.id === "wait");
      if (waitStep) waitStep.state = "failed";
      progressState.value.outcome = "unmatched";
      progressState.value.errorMessage = t("newTask.progress.unmatchedBody");
    }, LOCAL_MATCH_TIMEOUT_MS);
  }

  function backToEditFromProgress(): void {
    clearProgressTimers();
    launchAttemptGen += 1;
    deps.setStepDir("back");
    progressState.value = null;
    deps.focusComposerWhenReady();
  }

  function retryFromProgress(): void {
    clearProgressTimers();
    progressState.value = null;
    deps.onRetryLaunch();
  }

  function resetProgress(): void {
    clearProgressTimers();
    launchAttemptGen += 1;
    progressState.value = null;
  }

  function disposeProgress(): void {
    clearProgressTimers();
    launchAttemptGen += 1;
  }

  return {
    progressState,
    beginLaunchAttempt,
    setStepRunning,
    markStepDone,
    handleRemoteStage,
    markProgressUnmatched,
    failAttemptStep,
    completeProgressAndHandoff,
    enterLocalMatchWait,
    backToEditFromProgress,
    retryFromProgress,
    resetProgress,
    disposeProgress,
  };
}
