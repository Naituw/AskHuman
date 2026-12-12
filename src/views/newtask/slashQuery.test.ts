// @vitest-environment node
import { expect, it } from "vitest";
import { extractSlashQuery, removeSlashQuery } from "./slashQuery";

it.each([
  ["/", 1, { start: 0, end: 1, query: "" }],
  ["/review", 7, { start: 0, end: 7, query: "review" }],
  ["fix /rev later", 8, { start: 4, end: 8, query: "rev" }],
  ["fix\n/next", 9, { start: 4, end: 9, query: "next" }],
  ["fix\t/", 5, { start: 4, end: 5, query: "" }],
  ["fix\u00a0/skill", 10, { start: 4, end: 10, query: "skill" }],
  ["🧪 /review", 6, { start: 3, end: 6, query: "re" }],
] as const)("extracts the slash token before the caret in %j at %s", (text, caret, match) => {
  expect(extractSlashQuery(text, caret, caret)).toEqual(match);
});

it.each([
  ["", 0],
  ["/review", 0],
  ["/review ", 8],
  ["src/views/Foo.vue", 17],
  ["https://example.com", 19],
  ["fix./review", 11],
] as const)("ignores %j at %s", (text, caret) => {
  expect(extractSlashQuery(text, caret, caret)).toBeNull();
});

it("ignores a noncollapsed selection", () => {
  expect(extractSlashQuery("do /review", 4, 10)).toBeNull();
});

it("removes only the query range and preserves surrounding whitespace and UTF-16 caret offsets", () => {
  expect(removeSlashQuery("🧪  /rev\tfile", { start: 4, end: 8 })).toEqual({ text: "🧪  \tfile", caret: 4 });
  expect(removeSlashQuery("/review", { start: 0, end: 7 })).toEqual({ text: "", caret: 0 });
});
