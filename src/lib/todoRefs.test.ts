import { describe, expect, it } from "vitest";
import fixtureFile from "../../ios/Fixtures/wire-v1/todo_refs.json";
import { isTodoId, todoHref, todoIdOfHref, todoLabelFor, todoLink } from "./todoRefs";

interface Fixture {
  hrefs: { href: string; id: string | null; why: string }[];
  labels: { text: string; label: string }[];
}

const fixture = fixtureFile as Fixture;

describe("todoRefs", () => {
  it("reads every href of ios/Fixtures/wire-v1/todo_refs.json the way the Rust side does", () => {
    expect(fixture.hrefs.length).toBeGreaterThan(0);
    for (const c of fixture.hrefs) {
      expect(todoIdOfHref(c.href), `${c.href}: ${c.why}`).toBe(c.id);
    }
  });

  it("makes every label of the fixture", () => {
    expect(fixture.labels.length).toBeGreaterThan(0);
    for (const c of fixture.labels) {
      expect(todoLabelFor(c.text), JSON.stringify(c.text)).toBe(c.label);
    }
  });

  it("writes a link that reads back as the todo it names", () => {
    const id = "a1b2c3d4-0000-4000-8000-000000000001";
    const link = todoLink("Fix [the] login", id);
    expect(link).toBe(`[Fix (the) login](askhuman://todo/${id})`);
    expect(todoIdOfHref(todoHref(id))).toBe(id);
    expect(todoIdOfHref(link.slice(link.indexOf("(askhuman") + 1, -1))).toBe(id);
  });

  it("matches the scheme without regard to case, and only in ASCII", () => {
    expect(todoIdOfHref("ASKHUMAN://TODO/abc")).toBe("abc");
    // KELVIN SIGN lower-cases to an ASCII k but is not one.
    expect(todoIdOfHref("ASKHUMAN://todo/abc".replace("K", "\u212a"))).toBeNull();
  });

  it("counts a label's characters like Rust does, white space included", () => {
    // U+0085 is white space for Rust; U+FEFF is not.
    expect(todoLabelFor("a\u0085b")).toBe("a b");
    expect(todoLabelFor("a\ufeffb")).toBe("a\ufeffb");
    // Characters outside the BMP count once.
    expect(todoLabelFor("😀".repeat(30))).toBe("😀".repeat(30));
    expect(todoLabelFor("😀".repeat(31))).toBe(`${"😀".repeat(30)}…`);
  });

  it("limits an id to letters, digits, hyphen and underscore, at most 64 of them", () => {
    expect(isTodoId("a".repeat(64))).toBe(true);
    expect(isTodoId("a".repeat(65))).toBe(false);
    expect(isTodoId("")).toBe(false);
    expect(isTodoId("a b")).toBe(false);
  });
});
