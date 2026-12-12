// @vitest-environment node
import { flushPromises } from "@vue/test-utils";
import { effectScope, ref } from "vue";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AgentKind, TaskSkillsResult } from "../../lib/types";
import { useTaskSkills } from "./useTaskSkills";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const review = { name: "review", displayName: "Review", description: "Inspect changes", scope: "project" } as const;
const catalog: TaskSkillsResult = { skills: [review], deliveryMode: "nativeMulti", truncated: false };
const empty: TaskSkillsResult = { skills: [], deliveryMode: "guidedAll", truncated: false };

let scope: ReturnType<typeof effectScope>;
beforeEach(() => {
  invoke.mockReset().mockResolvedValue(catalog);
  scope = effectScope();
});
afterEach(() => scope.stop());

function setup(path = "/repo", agent: AgentKind | null = "codex") {
  const workspace = ref(path);
  const kind = ref<AgentKind | null>(agent);
  return { workspace, kind, ...scope.run(() => useTaskSkills(workspace, kind))! };
}

it("fetches only with a project and Agent and forwards force reload to the Tauri command", async () => {
  const state = setup("", null);
  state.workspace.value = "/repo";
  expect(invoke).not.toHaveBeenCalled();
  state.kind.value = "codex";
  expect(state.loading.value).toBe(true);
  expect(invoke).toHaveBeenCalledWith("new_task_skills", { workspace: "/repo", kind: "codex", forceReload: undefined });
  await flushPromises();
  expect(state.catalog.value).toEqual([review]);
  expect(state.deliveryMode.value).toBe("nativeMulti");

  invoke.mockResolvedValueOnce({ ...catalog, truncated: true });
  await state.reload(true);
  expect(invoke).toHaveBeenLastCalledWith("new_task_skills", { workspace: "/repo", kind: "codex", forceReload: true });
  expect(state.truncated.value).toBe(true);
});

it("keeps ordered choices and reconciles them against successful catalogs only", async () => {
  const state = setup();
  state.addSkill("review");
  state.addSkill("release");
  expect(state.chipItems.value.map(({ status }) => status)).toEqual(["checking", "checking"]);
  await flushPromises();
  expect(state.chipItems.value).toEqual([
    { name: "review", status: "available", skill: review },
    { name: "release", status: "unavailable", skill: undefined },
  ]);
  expect(state.hasUnavailable.value).toBe(true);

  invoke.mockRejectedValueOnce(new Error("Discovery failed"));
  state.workspace.value = "/other";
  expect(state.loading.value).toBe(true);
  expect(state.deliveryMode.value).toBeNull();
  expect(state.hasUnavailable.value).toBe(false);
  await flushPromises();
  expect(state.failed.value).toBe(true);
  expect(state.loading.value).toBe(false);
  expect(state.chipItems.value.map(({ status }) => status)).toEqual(["checking", "checking"]);

  invoke.mockResolvedValueOnce(empty);
  state.kind.value = "cursor";
  await flushPromises();
  expect(state.failed.value).toBe(false);
  expect(state.selectedSkills.value).toEqual(["review", "release"]);
  expect(state.chipItems.value.map(({ status }) => status)).toEqual(["unavailable", "unavailable"]);
  expect(state.deliveryMode.value).toBe("guidedAll");
});

it("ignores out-of-order context responses and invalidates an in-flight reload when the context is cleared", async () => {
  let finishFirst!: (result: TaskSkillsResult) => void;
  let rejectRefresh!: (reason: Error) => void;
  invoke.mockReturnValueOnce(new Promise<TaskSkillsResult>((resolve) => { finishFirst = resolve; }));
  const state = setup();
  state.addSkill("review");
  invoke.mockResolvedValueOnce(empty);
  state.workspace.value = "/other";
  await flushPromises();
  finishFirst(catalog);
  await flushPromises();
  expect(state.chipItems.value[0].status).toBe("unavailable");
  expect(state.deliveryMode.value).toBe("guidedAll");

  invoke.mockReturnValueOnce(new Promise<TaskSkillsResult>((_, reject) => { rejectRefresh = reject; }));
  const pending = state.reload(true);
  state.kind.value = null;
  rejectRefresh(new Error("Old request failed"));
  await pending;
  expect(state.failed.value).toBe(false);
  expect(state.loading.value).toBe(false);
  expect(state.chipItems.value[0].status).toBe("checking");
});

it("limits selection to eight distinct canonical names and supports remove and clear", async () => {
  const state = setup();
  const names = ["z", "a", "b", "c", "d", "e", "f", "g"];
  for (const name of names) expect(state.addSkill(name)).toBe(true);
  expect(state.addSkill("a")).toBe(false);
  expect(state.addSkill("ninth")).toBe(false);
  expect(state.selectedSkills.value).toEqual(names);
  state.removeSkill("a");
  expect(state.addSkill("a")).toBe(true);
  expect(state.selectedSkills.value).toEqual(["z", "b", "c", "d", "e", "f", "g", "a"]);
  state.clearSkills();
  await flushPromises();
  expect(state.chipItems.value).toEqual([]);
});
