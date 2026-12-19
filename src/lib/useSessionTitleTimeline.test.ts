import { effectScope, nextTick, shallowRef } from "vue";
import { expect, it, vi } from "vitest";
import { useSessionTitleTimeline } from "./useSessionTitleTimeline";

const query = vi.hoisted(() => vi.fn());
vi.mock("./ipc", () => ({ sessionTitleTimeline: query }));

it("ignores identical snapshots and reacts once to each rename, switch, re-enable or explicit invalidation", async () => {
  const scope = effectScope();
  const selected = shallowRef({ kind: "codex", id: "a", title: "First", enabled: true });
  query.mockResolvedValue([]);
  const timeline = scope.run(() => useSessionTitleTimeline({
    agentKind: () => selected.value.kind,
    sessionId: () => selected.value.id,
    title: () => selected.value.title,
    enabled: () => selected.value.enabled,
  }))!;
  expect(query.mock.calls).toEqual([["codex", "a"]]);
  query.mockClear();
  for (let i = 0; i < 5; i++) {
    selected.value = { ...selected.value };
    await nextTick();
  }
  expect(query).not.toHaveBeenCalled();
  selected.value = { ...selected.value, title: "Renamed" };
  await nextTick();
  selected.value = { kind: "claude", id: "b", title: "Other", enabled: true };
  await nextTick();
  selected.value = { ...selected.value, enabled: false };
  await nextTick();
  expect(query.mock.calls).toEqual([["codex", "a"], ["claude", "b"]]);
  selected.value = { ...selected.value, enabled: true };
  await nextTick();
  expect(query).toHaveBeenCalledTimes(3);
  await timeline.reload();
  expect(query).toHaveBeenCalledTimes(4);
  scope.stop();
});
