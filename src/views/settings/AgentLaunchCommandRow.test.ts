// Custom CLI launch command row on an Agent's Settings page: auto-save on Enter/blur, inline
// validation without persisting invalid commands, Escape revert, Reset, Test launch, and quiet
// status captions.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { ref } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type {
  AgentKind,
  AgentTaskReadiness,
  AppConfig,
  LaunchCommandInspectResult,
} from "../../lib/types";
import { settings } from "../setup/setup.testkit";
import AgentLaunchCommandRow from "./AgentLaunchCommandRow.vue";
import { AGENT_INSTALL_DOCS } from "./useAgentTasks";

const api = vi.hoisted(() => ({
  inspect: vi.fn(),
  test: vi.fn(),
  openPath: vi.fn(),
  context: vi.fn(),
}));

vi.mock("../../lib/ipc", () => ({
  agentLaunchCommandInspect: api.inspect,
  agentLaunchCommandTest: api.test,
  openPath: api.openPath,
}));
vi.mock("./context", () => ({
  useSettingsContext: api.context,
}));

let wrapper: VueWrapper | null = null;

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function okInspect(overrides: Partial<LaunchCommandInspectResult> = {}): LaunchCommandInspectResult {
  return {
    empty: false,
    valid: true,
    executable: "/Users/me/bin/agy-proxy",
    viaPowershell: false,
    prefixArgs: ["--profile", "work"],
    envKeys: [],
    error: null,
    errorCode: null,
    errorDetail: null,
    ...overrides,
  };
}

function readiness(kind: AgentKind, binaryReady: boolean): AgentTaskReadiness {
  return {
    kind,
    label: kind,
    command: kind === "antigravity" ? "agy" : kind,
    executable: binaryReady ? `/usr/local/bin/${kind}` : null,
    version: null,
    binaryReady,
    lifecycleReady: true,
    integrationReady: true,
    integrationMode: "cli",
    ready: binaryReady,
    launchSupported: true,
    diagnostics: [],
  };
}

function mountRow(
  agent: AgentKind = "antigravity",
  options: {
    saved?: string;
    preferDesktop?: boolean;
    binaryReady?: boolean;
  } = {},
) {
  const cfg: AppConfig = settings().config;
  if (options.saved) {
    cfg.agentTasks.launchCommands = { [agent]: options.saved };
  }
  const persist = vi.fn().mockResolvedValue(undefined);
  const invalidateAgentReadiness = vi.fn();
  const ensureAgentReadiness = vi.fn().mockResolvedValue(undefined);
  const config = ref<AppConfig | null>(cfg);
  const taskReadiness = ref<AgentTaskReadiness[]>(
    options.binaryReady === undefined ? [] : [readiness(agent, options.binaryReady)],
  );
  api.context.mockReturnValue({
    config,
    persist,
    invalidateAgentReadiness,
    ensureAgentReadiness,
    taskReadiness,
  });
  wrapper = mount(AgentLaunchCommandRow, {
    props: { agent, preferDesktop: options.preferDesktop ?? false },
    global: { plugins: [i18n] },
  });
  return { wrapper, config, persist, invalidateAgentReadiness, ensureAgentReadiness };
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  api.inspect.mockReset();
  api.test.mockReset();
  api.openPath.mockReset();
  api.context.mockReset();
});

afterEach(() => {
  wrapper?.unmount();
  wrapper = null;
});

describe("AgentLaunchCommandRow", () => {
  it("stays quiet on a single row when using the default command and CLI is ready", async () => {
    const { wrapper } = mountRow("antigravity", { binaryReady: true });
    await flushPromises();

    expect(api.inspect).not.toHaveBeenCalled();
    expect(wrapper.get('[data-testid="launch-command-input-antigravity"]').attributes("placeholder")).toBe("agy");
    expect(wrapper.find('[data-testid="launch-command-reset-antigravity"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="launch-command-summary-antigravity"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="launch-command-missing-antigravity"]').exists()).toBe(false);
  });

  it("shows a missing-CLI caption with the install guide link when default CLI is absent", async () => {
    const { wrapper } = mountRow("claude", { binaryReady: false });
    await flushPromises();

    const missing = wrapper.get('[data-testid="launch-command-missing-claude"]');
    expect(missing.text()).toContain("claude not detected");
    await wrapper.get('[data-testid="launch-command-install-claude"]').trigger("click");
    expect(api.openPath).toHaveBeenCalledWith(AGENT_INSTALL_DOCS.claude);
  });

  it("validates, persists, re-enables Test & Reset, and renders resolved details on commit", async () => {
    api.inspect.mockResolvedValue(
      okInspect({
        executable: "C:\\scripts\\my-agy.ps1",
        viaPowershell: true,
        envKeys: ["HTTP_PROXY"],
      }),
    );
    const { wrapper, config, persist, invalidateAgentReadiness } = mountRow("antigravity", {
      preferDesktop: true,
    });
    await flushPromises();

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value =
      "HTTP_PROXY=http://127.0.0.1:7890 C:\\scripts\\my-agy.ps1 --profile work";
    await input.trigger("input");
    await input.trigger("change");
    await flushPromises();

    expect(api.inspect).toHaveBeenCalledTimes(1);
    expect(config.value?.agentTasks.launchCommands).toEqual({
      antigravity: "HTTP_PROXY=http://127.0.0.1:7890 C:\\scripts\\my-agy.ps1 --profile work",
    });
    expect(persist).toHaveBeenCalledOnce();
    expect(invalidateAgentReadiness).toHaveBeenCalledWith("antigravity");

    // Both Test and Reset must be enabled after saving completes.
    expect(wrapper.get('[data-testid="launch-command-test-antigravity"]').attributes("disabled")).toBeUndefined();
    expect(wrapper.get('[data-testid="launch-command-reset-antigravity"]').attributes("disabled")).toBeUndefined();

    const summary = wrapper.get('[data-testid="launch-command-summary-antigravity"]').text();
    expect(summary).toContain("C:\\scripts\\my-agy.ps1");
    expect(summary).toContain("PowerShell -File");
    expect(summary).toContain("Env: HTTP_PROXY");
    expect(summary).toContain("Used for terminal launches only");
    expect(summary).not.toContain("127.0.0.1:7890");
  });

  it("renders full shell-syntax error (including literal pipe) in both English and Chinese without persisting", async () => {
    api.inspect.mockResolvedValue({
      empty: false,
      valid: false,
      executable: null,
      viaPowershell: false,
      prefixArgs: [],
      envKeys: [],
      error: "Shell operators are unsupported.",
      errorCode: "shellSyntax",
      errorDetail: null,
    });
    const { wrapper, config, persist } = mountRow("antigravity");
    await flushPromises();

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value = "agy | tee out.log";
    await input.trigger("input");
    await input.trigger("change");
    await flushPromises();

    expect(persist).not.toHaveBeenCalled();
    expect(config.value?.agentTasks.launchCommands).toBeUndefined();
    const enError = wrapper.get('[data-testid="launch-command-error-antigravity"]').text();
    expect(enError).toContain("Unquoted shell syntax (|, &, ;, >, <, $(...))");
    expect(wrapper.get('[data-testid="launch-command-test-antigravity"]').attributes("disabled")).toBeDefined();

    i18n.global.locale.value = "zh";
    await input.trigger("change");
    await flushPromises();
    expect(wrapper.get('[data-testid="launch-command-error-antigravity"]').text()).toContain(
      "不支持未引用的 Shell 语法（|、&、;、>、<、$(...)）",
    );
  });

  it("uses structured errorDetail so localized missing-executable messages do not duplicate English prefixes", async () => {
    i18n.global.locale.value = "zh";
    api.inspect.mockResolvedValue({
      empty: false,
      valid: false,
      executable: null,
      viaPowershell: false,
      prefixArgs: [],
      envKeys: [],
      error: "Executable not found: my-missing-agy",
      errorCode: "executableNotFound",
      errorDetail: "my-missing-agy",
    });
    const { wrapper } = mountRow("antigravity");
    await flushPromises();

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value = "my-missing-agy";
    await input.trigger("input");
    await input.trigger("change");
    await flushPromises();

    expect(wrapper.get('[data-testid="launch-command-error-antigravity"]').text()).toBe(
      "找不到可执行文件：my-missing-agy",
    );
  });

  it("ignores delayed inspection responses when newer typing arrives", async () => {
    const first = deferred<LaunchCommandInspectResult>();
    api.inspect.mockReturnValueOnce(first.promise);
    const { wrapper, config, persist } = mountRow("antigravity");
    await flushPromises();

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value = "one";
    await input.trigger("input");
    await input.trigger("change");

    // User keeps typing before the first inspection finishes.
    (input.element as HTMLInputElement).value = "two";
    await input.trigger("input");
    first.resolve(okInspect({ executable: "/usr/local/bin/one" }));
    await flushPromises();

    expect((input.element as HTMLInputElement).value).toBe("two");
    expect(persist).not.toHaveBeenCalled();
    expect(config.value?.agentTasks.launchCommands).toBeUndefined();
  });

  it("rolls back config and surfaces an error when persistence fails, allowing retry", async () => {
    api.inspect.mockResolvedValue(okInspect({ executable: "/Users/me/bin/my-agy" }));
    const { wrapper, config, persist } = mountRow("antigravity");
    persist.mockRejectedValueOnce(new Error("disk full"));
    await flushPromises();

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value = "~/bin/my-agy";
    await input.trigger("input");
    await input.trigger("keydown", { key: "Enter" });
    await flushPromises();

    expect(config.value?.agentTasks.launchCommands).toBeUndefined();
    expect(wrapper.get('[data-testid="launch-command-error-antigravity"]').text()).toContain("disk full");

    // Pressing Enter again retries persistence and succeeds.
    persist.mockResolvedValueOnce(undefined);
    await input.trigger("keydown", { key: "Enter" });
    await flushPromises();

    expect(persist).toHaveBeenCalledTimes(2);
    expect(config.value?.agentTasks.launchCommands).toEqual({ antigravity: "~/bin/my-agy" });
    expect(wrapper.find('[data-testid="launch-command-error-antigravity"]').exists()).toBe(false);
  });

  it("restores only the failed agent while a sibling command changes", async () => {
    api.inspect.mockResolvedValue(okInspect());
    const { wrapper, config, persist } = mountRow("codex", { saved: "original" });
    const write = deferred<void>();
    persist.mockReturnValueOnce(write.promise);
    await wrapper.get('[data-testid="launch-command-input-codex"]').setValue("replacement");
    await flushPromises();
    const tasks = config.value!.agentTasks;
    expect(tasks.launchCommands).toEqual({ codex: "replacement" });
    tasks.launchCommands!.claude = "other";
    write.reject(new Error("disk full"));
    await flushPromises();
    expect(tasks.launchCommands).toEqual({ codex: "original", claude: "other" });
  });

  it("reverts uncommitted edits on Escape without saving", async () => {
    api.inspect.mockResolvedValue(okInspect());
    const { wrapper, persist } = mountRow("antigravity", { saved: "~/bin/agy-proxy" });
    await flushPromises();

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value = "broken | cmd";
    await input.trigger("input");
    await input.trigger("keydown", { key: "Escape" });
    await flushPromises();

    expect((input.element as HTMLInputElement).value).toBe("~/bin/agy-proxy");
    expect(persist).not.toHaveBeenCalled();
  });

  it("clears the saved command on Reset and re-fetches readiness for that Agent", async () => {
    api.inspect.mockResolvedValue(okInspect());
    const { wrapper, config, persist, invalidateAgentReadiness, ensureAgentReadiness } = mountRow(
      "antigravity",
      { saved: "~/bin/agy-proxy" },
    );
    await flushPromises();

    await wrapper.get('[data-testid="launch-command-reset-antigravity"]').trigger("click");
    await flushPromises();

    expect(config.value?.agentTasks.launchCommands).toBeUndefined();
    expect(persist).toHaveBeenCalledOnce();
    expect(invalidateAgentReadiness).toHaveBeenCalledWith("antigravity");
    expect(ensureAgentReadiness).toHaveBeenCalledWith("antigravity");
    expect(wrapper.find('[data-testid="launch-command-reset-antigravity"]').exists()).toBe(false);
  });

  it("passes explicit empty string to Test when testing the default command", async () => {
    api.test.mockResolvedValue({ executable: "/usr/local/bin/agy", terminal: "system" });
    const { wrapper } = mountRow("antigravity", { binaryReady: true });
    await flushPromises();

    await wrapper.get('[data-testid="launch-command-test-antigravity"]').trigger("click");
    await flushPromises();

    expect(api.test).toHaveBeenCalledWith("antigravity", "");
  });

  it("commits a valid dirty command before launching a test terminal session and drops stale test responses", async () => {
    api.inspect.mockResolvedValue(okInspect({ executable: "/Users/me/bin/my-agy" }));
    const slowTest = deferred<{ executable: string; terminal: string }>();
    api.test.mockReturnValueOnce(slowTest.promise);
    const { wrapper, persist } = mountRow("antigravity");
    await flushPromises();

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value = "~/bin/my-agy --profile work";
    await input.trigger("input");
    await wrapper.get('[data-testid="launch-command-test-antigravity"]').trigger("click");
    await flushPromises();

    expect(persist).toHaveBeenCalledOnce();
    expect(api.test).toHaveBeenCalledWith("antigravity", "~/bin/my-agy --profile work");

    // User switches to editing another command before the slow test returns.
    (input.element as HTMLInputElement).value = "~/bin/newer-agy";
    await input.trigger("input");
    slowTest.resolve({ executable: "/Users/me/bin/my-agy", terminal: "system" });
    await flushPromises();

    expect(wrapper.find('[data-testid="launch-command-notice-antigravity"]').exists()).toBe(false);
  });

  it("restores the saved validation error on Escape when the saved command is invalid", async () => {
    api.inspect.mockResolvedValue({
      empty: false,
      valid: false,
      executable: null,
      viaPowershell: false,
      prefixArgs: [],
      envKeys: [],
      error: "Executable not found: missing-agy",
      errorCode: "executableNotFound",
      errorDetail: "missing-agy",
    });
    const { wrapper } = mountRow("antigravity", { saved: "missing-agy" });
    await flushPromises();
    expect(wrapper.get('[data-testid="launch-command-error-antigravity"]').text()).toContain("missing-agy");

    const input = wrapper.get('[data-testid="launch-command-input-antigravity"]');
    (input.element as HTMLInputElement).value = "other";
    await input.trigger("input");
    await input.trigger("keydown", { key: "Escape" });
    await flushPromises();

    expect(wrapper.get('[data-testid="launch-command-error-antigravity"]').text()).toContain("missing-agy");
    expect(wrapper.get('[data-testid="launch-command-test-antigravity"]').attributes("disabled")).toBeDefined();
  });

  it("does not report an installed-but-unsupported Pi binary as missing", async () => {
    const cfg: AppConfig = settings().config;
    const config = ref<AppConfig | null>(cfg);
    const piOld: AgentTaskReadiness = {
      ...readiness("pi", false),
      executable: "/opt/homebrew/bin/pi",
      version: "0.81.9",
    };
    api.context.mockReturnValue({
      config,
      persist: vi.fn(),
      invalidateAgentReadiness: vi.fn(),
      taskReadiness: ref([piOld]),
    });
    wrapper = mount(AgentLaunchCommandRow, {
      props: { agent: "pi" },
      global: { plugins: [i18n] },
    });
    await flushPromises();

    expect(wrapper.find('[data-testid="launch-command-missing-pi"]').exists()).toBe(false);
  });
});
