import { expect, it, vi } from "vitest";
import { agentLogoCssUrl } from "../lib/agentRefLogos";
import { AGENT_KINDS } from "../lib/agentRefs";

async function readAgentRefsCss() {
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  return readFileSync("src/styles/agentRefs.css", "utf8");
}

it("draws agent-ref chips inline with cloned corners, non-text ::before logo+dot, and no CSS mask", async () => {
  const css = await readAgentRefsCss();
  const pill = css.split(".markdown-body a.md-agent-ref {")[1]?.split("}")[0];
  expect(pill).toContain("--md-gap: .25em;");
  expect(pill).toContain("display: inline;");
  expect(pill).toContain("-webkit-box-decoration-break: clone;");
  expect(pill).toContain("box-decoration-break: clone;");
  expect(pill).toContain("border-radius: 6px;");

  const before = css.split(".markdown-body a.md-agent-ref::before {")[1]?.split("}")[0];
  expect(before).toContain('content: "\\2060";');
  expect(before).toContain("pointer-events: none;");
  expect(before).toContain("var(--agent-dot");
  expect(before).toContain("var(--agent-logo");
  expect(before).not.toContain("mask");

  for (const kind of AGENT_KINDS) {
    expect(css).toContain(`[data-agent-kind="${kind}"] { --agent-logo: var(--agent-logo-${kind}); }`);
    const url = agentLogoCssUrl(kind);
    expect(url).toContain('url("data:image/svg+xml,');
    const decoded = decodeURIComponent(url.slice('url("data:image/svg+xml,'.length, -2));
    expect(decoded).toContain("<svg");
    expect(decoded).toContain("<rect");
  }
  for (const state of ["working", "waiting", "idle", "ended", "gone"]) {
    expect(css).toContain(`a.md-agent-ref:is(.is-${state}, [data-agent-state="${state}"])`);
  }
});
