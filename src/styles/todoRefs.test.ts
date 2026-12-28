import { expect, it, vi } from "vitest";

async function linkIcons() {
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  return readFileSync("ios/AskHuman/Resources/WebMarkdown/link-icons.css", "utf8");
}

it("wraps todo links with cloned corners and keeps the status icon with the first character", async () => {
  const css = await linkIcons();
  const rule = (selector: string) => css.split(`.markdown-body ${selector} {`)[1]?.split("}")[0];
  const pill = rule("a.md-todo-ref");
  expect(pill).toContain("--md-gap: .25em;");
  expect(pill).toContain("display: inline;");
  expect(pill).toContain("-webkit-box-decoration-break: clone;");
  expect(pill).toContain("\n  box-decoration-break: clone;");
  expect(pill).toContain("border-radius: 6px;");
  expect(pill).toContain("line-height: 1.78;");
  expect(rule(":not(pre) > code")).toContain("display: inline-block;");
  expect(css).not.toContain("a.md-todo-ref,\n.markdown-body :not(pre) > code");

  const icon = rule("a.md-todo-ref::before");
  expect(icon).toContain('content: "\\2060";');
  expect(icon).toContain("display: inline;");
  expect(icon).toContain("pointer-events: none;");
  expect(icon).toContain("padding-inline-start: 1.02em;");
  expect(icon).toContain("background: var(--todo-ring, var(--todo-ring-open)) left center / .64em .64em no-repeat;");
  expect(icon).not.toContain("mask");
  for (const name of ["claimed", "waiting", "done", "gone"]) {
    const state = rule(`a.md-todo-ref:is(.is-${name}, [data-todo-state="${name}"])`);
    expect(state).toContain(`--todo-ring: var(--todo-ring-${name});`);
  }
  expect(css).toMatch(/\.is-unavailable, \[data-todo-unavailable\]\)::before\s*\{\s*opacity: \.58;/);
});

it("uses the chosen todo ring palette and matches it when following a dark system", async () => {
  const css = await linkIcons();
  const dark = css.split(".theme-dark .markdown-body a.md-todo-ref {")[1].split("}")[0];
  const system = css.match(/@media \(prefers-color-scheme: dark\)\s*\{\s*:root:not\(\.theme-light\) \.markdown-body a\.md-todo-ref \{([^}]+)\}/);
  expect(system?.[1].trim().replace(/\n +/g, "\n")).toBe(dark.trim().replace(/\n +/g, "\n"));

  const light = css.split("\n.markdown-body a.md-todo-ref {")[1].split("}")[0];
  for (const [theme, neutral, claimed, waiting, done] of [
    [light, "rgba(60,60,67,0.6)", "#1857c8", "#ff9500", "#34c759"],
    [dark, "rgba(235,235,245,0.6)", "#75b2ff", "#ff9f0a", "#30d158"],
  ]) {
    const svg = (name: string) => decodeURIComponent(theme.split(`--todo-ring-${name}: url("data:image/svg+xml,`)[1].split('"')[0]);
    expect(svg("open")).toContain(`r='6' fill='none' stroke='${neutral}' stroke-width='2.6'`);
    expect(svg("claimed")).toContain(`stroke='${claimed}'`);
    expect(svg("claimed")).toContain(`d='M8 2a6 6 0 0 0 0 12Z' fill='${claimed}'`);
    expect(svg("waiting")).toContain(`r='7.3' fill='${waiting}'`);
    expect(svg("done")).toContain(`r='7.3' fill='${done}'`);
    expect(svg("gone")).toContain(`stroke='${neutral}' stroke-width='2.6' stroke-dasharray='3.6 2.8'`);
  }
});
