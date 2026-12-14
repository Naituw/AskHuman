// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { directoryOf, isFileLinkLabel, localFileTarget, resolveMarkdownLink } from "./markdownLinks";

vi.mock("./ipc", () => ({ openPath: vi.fn(async () => {}) }));

describe("authored Markdown link destinations", () => {
  it.each([
    ["/Users/test/report.md", "", "/Users/test/report.md"],
    ["/Users/test/report.md:82", "", "/Users/test/report.md"],
    ["/Users/test/report.md:82:5", "", "/Users/test/report.md"],
    ["/Users/test/report.md#L82", "", "/Users/test/report.md"],
    ["/Users/test/My%20Report%20%E4%B8%AD%E6%96%87.md:8", "", "/Users/test/My Report 中文.md"],
    ["/Users/test/name%3A82", "", "/Users/test/name:82"],
    ["docs/report.md:8", "/project", "/project/docs/report.md"],
    ["../report.md", "/project/docs/", "/project/docs/../report.md"],
    ["C:/project/report.md:8:2", "", "C:/project/report.md"],
    ["C:%5Cproject%5Creport.md:8", "", "C:\\project\\report.md"],
    ["docs/report.md", "C:\\project", "C:\\project\\docs/report.md"],
    ["file:///Users/test/My%20Report.md:8", "", "/Users/test/My Report.md"],
    ["file:///C:/project/report.md#L8", "", "C:/project/report.md"],
    ["https://example.com/report:82#L8", "", "https://example.com/report:82#L8"],
    ["mailto:test@example.com", "", "mailto:test@example.com"],
    ["//example.com/report", "", "https://example.com/report"],
  ])("resolves %s using only its authored path and project", (href, baseDirectory, target) => {
    expect(resolveMarkdownLink(href, baseDirectory)).toEqual({ kind: "open", target });
  });

  it.each([
    "", "docs/report.md", "?view=settings", "tauri://localhost/index.html", "ftp://example.com/report",
    "javascript:alert(1)", "data:text/html,test", "/file%XX", "/file%00",
    "\\\\server\\share\\report.md:8", "file://server/share/report.md",
  ])("does not open unsupported destination %s", href => {
    expect(resolveMarkdownLink(href)).toBeNull();
  });

  it("resolves an in-document fragment without opening the file", () => {
    expect(resolveMarkdownLink("#%E4%B8%AD%E6%96%87")).toEqual({ kind: "fragment", target: "中文" });
  });
});

describe("the local file a link names", () => {
  it.each([
    ["/Users/test/report.md:82", ""],
    ["docs/report.md", "/project"],
    ["C:/project/report.md", ""],
    ["file:///Users/test/My%20Report.md", ""],
  ])("takes %s as a file", (href, base) => {
    const link = resolveMarkdownLink(href, base);
    expect(localFileTarget(link)).toBe((link as { target: string }).target);
  });

  it.each([
    "https://example.com/report", "http://example.com", "mailto:test@example.com", "//example.com/report",
    "#section", "docs/report.md", "javascript:alert(1)",
  ])("does not take %s as a file", href => {
    expect(localFileTarget(resolveMarkdownLink(href))).toBeNull();
  });

  it("is null for no link at all", () => {
    expect(localFileTarget(null)).toBeNull();
  });
});

describe("the folder of a file path", () => {
  it.each([
    ["/Users/test/docs/report.md", "/Users/test/docs"],
    ["/report.md", "/"],
    ["C:\\project\\docs\\report.md", "C:\\project\\docs"],
    ["C:/project/report.md", "C:/project"],
    ["C:\\report.md", "C:"],
    ["\\\\server\\share\\docs\\report.md", "\\\\server\\share\\docs"],
    // The canonical path of a Windows file: `/` does not work behind the verbatim prefix, so it is dropped.
    ["\\\\?\\C:\\project\\docs\\report.md", "C:\\project\\docs"],
    ["\\\\?\\UNC\\server\\share\\report.md", "\\\\server\\share"],
    ["report.md", ""],
  ])("%s lives in %s", (path, directory) => {
    expect(directoryOf(path)).toBe(directory);
  });

  it("is the base a relative link in that file resolves against", () => {
    expect(localFileTarget(resolveMarkdownLink("../b.md:3", directoryOf("/p/docs/a.md")))).toBe("/p/docs/../b.md");
    expect(localFileTarget(resolveMarkdownLink("sub/b.md", directoryOf("\\\\?\\C:\\p\\a.md")))).toBe("C:\\p\\sub/b.md");
  });
});

describe("inline-code file link labels", () => {
  it.each([
    ["plan.md", "file:///Users/test/project/plan.md", "/Users/test/project/plan.md"],
    ["docs/plan.md", "docs/plan.md", "/project/docs/plan.md"],
    ["./docs/plan.md", "docs/plan.md", "/project/docs/plan.md"],
    ["AccountCredential.m:1017", "file:///app/AccountCredential.m#L1017", "/app/AccountCredential.m"],
    ["AccountCredential.m#L1017", "file:///app/AccountCredential.m:1017", "/app/AccountCredential.m"],
    ["a.rs:12-20", "src/a.rs#L12-L20", "/project/src/a.rs"],
    ["a.rs:12:5", "src/a.rs#L12C5", "/project/src/a.rs"],
    ["My File.md", "file:///tmp/My%20File.md", "/tmp/My File.md"],
    ["docs/", "/project/docs/", "/project/docs/"],
    ["C:\\work\\App.ts", "file:///c:/work/app.ts", "c:/work/app.ts"],
    [":42", "/project/a.rs:42", "/project/a.rs"],
  ])("matches %s against %s", (label, href, resolved) => {
    expect(isFileLinkLabel(label, href, resolved)).toBe(true);
  });

  it.each([
    ["hasSession", "file:///app/AccountCredential.m#L100", "/app/AccountCredential.m"],
    ["plan.md", "file:///tmp/other-plan.md", "/tmp/other-plan.md"],
    ["a.rs:99", "src/a.rs#L12", "/project/src/a.rs"],
    ["文档", "./doc.md", "/project/doc.md"],
    [":42", "/project/a.rs", "/project/a.rs"],
    ["", "/project/plan.md", "/project/plan.md"],
  ])("does not match %s against %s", (label, href, resolved) => {
    expect(isFileLinkLabel(label, href, resolved)).toBe(false);
  });
});
