import { valuesEqual } from "./preferenceSync";
import type { AppConfig, ConfigPatchOp, SecretActions } from "./types";

export const secretPaths: Record<keyof SecretActions, string> = {
  dingdingSecret: "channels.dingding.clientSecret",
  feishuSecret: "channels.feishu.appSecret",
  telegramToken: "channels.telegram.botToken",
  slackBotToken: "channels.slack.botToken",
  slackAppToken: "channels.slack.appToken",
  iosBrokerPassword: "channels.ios.password",
};

const separateWrites = new Set([
  ...Object.values(secretPaths),
  "general.collaborationStyle",
  "general.collaborationStyleCustomText",
  "general.agentCollaborationStyles",
  "sessionTitle",
  "agentCollaboration",
]);

// Rust omits these fields at their defaults. Missing launch commands form an empty map.
const defaults: Record<string, unknown> = {
  "channels.popup.windowMode": "merged",
  "channels.ios.mode": "broker",
  "channels.ios.directHost": "",
  "channels.ios.directPort": 0,
  "channels.ios.macIcon": "",
  "channels.ios.insecureLocal": false,
  "agentTasks.launchCommands": {},
  "general.quickReplies": null,
};

type Fields = Record<string, unknown>;

export function configValue(config: AppConfig, path: string) {
  return path.split(".").reduce<unknown>((obj, key) => (obj as Fields)?.[key], config) ?? defaults[path];
}

export function setConfigValue(config: AppConfig, path: string, value: unknown) {
  const parts = path.split(".");
  const key = parts.pop()!;
  const parent = parts.reduce((obj, part) => (obj[part] ??= {}) as Fields, config as unknown as Fields);
  if (value === undefined) delete parent[key];
  else parent[key] = value;
}

export function diffSettingsOps(
  baseline: AppConfig,
  current: AppConfig,
  explicitRemovals: ReadonlySet<string>,
): ConfigPatchOp[] {
  const ops: ConfigPatchOp[] = [];
  // An override may be present on disk even when both effective values were omitted.
  for (const path of explicitRemovals) {
    if (![...separateWrites].some(section => path === section || path.startsWith(section + "."))) {
      ops.push({ op: "remove", path });
    }
  }
  function visit(path: string, before: unknown, after: unknown) {
    if (separateWrites.has(path) || explicitRemovals.has(path)) return;
    before ??= defaults[path];
    after ??= defaults[path];
    if (path === "general.quickReplies") {
      if (valuesEqual(before, after)) return;
      ops.push(Array.isArray(after) ? { op: "set", path, value: [...after] } : { op: "remove", path });
    } else if ((before !== null && typeof before === "object") || (after !== null && typeof after === "object")) {
      const left = (before ?? {}) as Fields;
      const right = (after ?? {}) as Fields;
      // Walk both sides so deleting the last command still removes the individual agent.
      for (const key of new Set([...Object.keys(left), ...Object.keys(right)])) {
        visit(path ? path + "." + key : key, left[key], right[key]);
      }
    } else if (before !== after) {
      ops.push(after === undefined ? { op: "remove", path } : { op: "set", path, value: after });
    }
  }
  visit("", baseline, current);
  return ops;
}

export function submittedValue(op: ConfigPatchOp, current: AppConfig) {
  if (op.op === "set") return op.value;
  if (op.path.startsWith("agentTasks.launchCommands.")) return undefined;
  return op.path in defaults ? defaults[op.path] : configValue(current, op.path);
}
