// @vitest-environment node
import { describe, expect, it } from "vitest";
import { parseTodosMemory } from "./viewMemory";

describe("parseTodosMemory", () => {
  it("reads what the window stores", () => {
    expect(parseTodosMemory({ all: false, project: "/w/app" })).toEqual({ all: false, project: "/w/app" });
    expect(parseTodosMemory({ all: true, project: "/w/app" })).toEqual({ all: true, project: "/w/app" });
  });

  it("refuses what is not a memory", () => {
    expect(parseTodosMemory(null)).toBeNull();
    expect(parseTodosMemory("/w/app")).toBeNull();
    expect(parseTodosMemory({ project: "/w/app" })).toBeNull();
    expect(parseTodosMemory({ all: "yes", project: "/w/app" })).toBeNull();
    expect(parseTodosMemory({ all: false, project: 3 })).toBeNull();
  });
});
