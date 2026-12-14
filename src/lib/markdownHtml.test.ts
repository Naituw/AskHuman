import { beforeAll, expect, it } from "vitest";
import cases from "../../ios/Fixtures/wire-v1/markdown-html.json";
import { markdownReady, renderMarkdown } from "./markdown";
import { serializeTableToMarkdown } from "./wideBlocks";

beforeAll(() => markdownReady);

function render(source: string) {
  const content = document.createElement("div");
  content.innerHTML = renderMarkdown(source, { localImages: true, todoRefs: true, baseDirectory: "/project" });
  return content;
}

it.each(cases)("$name", ({ source, counts, label, text }) => {
  const root = render(source);
  for (const [selector, count] of Object.entries(counts)) {
    expect(root.querySelectorAll(selector), selector).toHaveLength(count!);
  }
  if (label) expect(root.querySelector("td")?.dataset.colLabel).toBe(label);
  for (const part of text ?? []) expect(root.textContent).toContain(part);
});

it("keeps literal tags and actual breaks distinct when a table is copied", () => {
  const original = render("| A<br>B | C |\n|---|---|\n| one<br><br>two | `<br>` and &lt;br&gt; |");
  const source = serializeTableToMarkdown(original.querySelector("table")!);
  const pasted = render(source);
  expect(pasted.querySelectorAll("br")).toHaveLength(3);
  expect(pasted.querySelectorAll("td")[1].textContent).toBe("<br> and <br>");
});

it("copies a spanned table with its grid intact", () => {
  const original = render(cases.find(c => c.name === "merged HTML table")!.source);
  const source = serializeTableToMarkdown(original.querySelector("table")!);
  const pasted = render(source);
  expect(pasted.querySelector("[colspan]")?.getAttribute("colspan")).toBe("2");
  expect(pasted.querySelector("[rowspan] br")).toBeTruthy();
  expect(source).not.toContain("data-grid-only");
});

it("keeps local picture sources inert and scoped to their own fallback image", () => {
  const root = render('<picture><source media="(prefers-color-scheme: dark)" srcset="night.webp"><img src="day.webp"></picture><img src="next.jpg">');
  expect(root.querySelector("img")?.dataset.mdDark).toBe("/project/night.webp");
  expect(root.querySelectorAll("[data-md-dark]")).toHaveLength(1);
  expect(root.querySelector("source, [srcset], [src]")).toBeNull();
  expect(root.textContent).not.toContain("<source");
  expect(render('`<source>` and List<T>').textContent).toContain("<source> and List<T>");
});

it("resolves a local link or image through its Markdown handler", () => {
  const root = render('<a href="readme.md">link</a> <img src="img.png" alt="demo">');
  expect(root.querySelector("a")?.dataset.localFile).toBe("/project/readme.md");
  expect(root.querySelector("img")?.dataset.localImage).toBe("/project/img.png");
  expect(root.querySelector("img")?.hasAttribute("src")).toBe(false);
});

it("reveals nested disclosures on search and annotation navigation", async () => {
  const { scrollFindMarkIntoView } = await import("./findInDom");
  const { scrollToNote, ID_ATTR } = await import("./annotations");
  const root = render("<details><summary>One</summary><details><summary>Two</summary>matched</details></details>");
  const mark = document.createElement("mark");
  mark.setAttribute(ID_ATTR, "1");
  mark.textContent = "matched";
  root.querySelector("details details")!.append(mark);
  scrollFindMarkIntoView(mark, root, 0);
  expect(root.querySelectorAll("details[open]")).toHaveLength(2);
  root.querySelectorAll("details").forEach(el => el.open = false);
  expect(scrollToNote(root, 1, false)).toBe(true);
  expect(root.querySelectorAll("details[open]")).toHaveLength(2);
});
