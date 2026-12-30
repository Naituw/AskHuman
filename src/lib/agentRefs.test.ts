import { describe, expect, it } from "vitest";
import fixtureFile from "../../ios/Fixtures/wire-v1/agent_refs.json";
import {
  agentHref,
  agentKindLabel,
  agentLabelFor,
  agentLink,
  bareSessionIdOf,
  findAgentRefs,
  flattenAgentRefs,
  isAgentRefId,
  isUuidV7,
  parseAgentHref,
  parseAgentKind,
  parseAgentRefKey,
  shortAgentId,
  targetOfAgentReference,
  tryAgentLink,
} from "./agentRefs";

interface AgentRefsFixture {
  hrefs: { href: string; kind: string | null; id: string | null; key: string | null; why: string }[];
  shortIds: { id: string; peers: string[]; short: string; why: string }[];
  labels: { text: string; label: string }[];
  flatten: { text: string; titles: Record<string, string>; plain: string; why: string }[];
  targets: { raw: string; target: string | null; why: string }[];
}

const fixture = fixtureFile as AgentRefsFixture;

describe("agentRefs shared wire-v1 fixture", () => {
  it("passes 100% of hrefs cases", () => {
    expect(fixture.hrefs.length).toBeGreaterThan(0);
    for (const c of fixture.hrefs) {
      const parsed = parseAgentHref(c.href);
      if (c.key !== null) {
        expect(parsed, `${c.href}: ${c.why}`).toEqual({
          kind: c.kind,
          id: c.id,
          key: c.key,
        });
      } else {
        expect(parsed, `${c.href}: ${c.why}`).toBeNull();
      }
    }
  });

  it("passes 100% of shortIds cases", () => {
    expect(fixture.shortIds.length).toBeGreaterThan(0);
    for (const c of fixture.shortIds) {
      expect(shortAgentId(c.id, c.peers), `${c.id}: ${c.why}`).toBe(c.short);
    }
  });

  it("passes 100% of labels cases", () => {
    expect(fixture.labels.length).toBeGreaterThan(0);
    for (const c of fixture.labels) {
      expect(agentLabelFor(c.text), JSON.stringify(c.text)).toBe(c.label);
    }
  });

  it("passes 100% of flatten cases", () => {
    expect(fixture.flatten.length).toBeGreaterThan(0);
    for (const c of fixture.flatten) {
      expect(flattenAgentRefs(c.text, c.titles), `${c.why}: ${c.text}`).toBe(c.plain);
    }
  });

  it("passes 100% of targets cases", () => {
    expect(fixture.targets.length).toBeGreaterThan(0);
    for (const c of fixture.targets) {
      expect(targetOfAgentReference(c.raw), `${c.raw}: ${c.why}`).toBe(c.target);
    }
  });
});

describe("agentRefs helpers & edge cases", () => {
  it("matches scheme, host, and kind ASCII case-insensitively without Unicode case folding", () => {
    expect(parseAgentHref("ASKHUMAN://AGENT/Codex:AbCd1234")).toEqual({
      kind: "codex",
      id: "AbCd1234",
      key: "codex:AbCd1234",
    });
    // Kelvin sign (U+212A) lowercases to 'k' under Unicode folding, which must be rejected.
    expect(parseAgentHref("ASKHUMAN://agent/codex:abcd".replace("K", "\u212a"))).toBeNull();
    expect(parseAgentKind("gro\u212a")).toBeNull();
    expect(parseAgentRefKey("  DSH:sess_01  ")).toEqual({
      kind: "dsh",
      id: "sess_01",
      key: "dsh:sess_01",
    });
  });

  it("extracts bare sessionId from canonical resolvedId for openConsoleTarget", () => {
    expect(bareSessionIdOf("codex:0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b")).toBe(
      "0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b",
    );
    expect(bareSessionIdOf("claude:ns:sess:42")).toBe("ns:sess:42");
    expect(bareSessionIdOf("AntiGravity:abc-123")).toBe("abc-123");
    expect(bareSessionIdOf("unknown:abc-123")).toBeNull();
    expect(bareSessionIdOf("codex:")).toBeNull();
    expect(bareSessionIdOf("bare-no-colon")).toBeNull();
    expect(bareSessionIdOf(null)).toBeNull();
    expect(bareSessionIdOf(undefined)).toBeNull();
  });

  it("validates UUIDv7, labels, and tryAgentLink boundaries matching Rust", () => {
    expect(isUuidV7("0195a1b2-3c4d-7e8f-8a1b-2c3d4e5f6a7b")).toBe(true);
    expect(isUuidV7("0195a1b2-3c4d-4e8f-8a1b-2c3d4e5f6a7b")).toBe(false);
    expect(isUuidV7("0195a1b2-3c4d-7e8f-ca1b-2c3d4e5f6a7b")).toBe(false);

    // U+0085 is Rust whitespace; U+FEFF is not. Non-BMP emoji counts as 1 Unicode scalar.
    expect(agentLabelFor("a\u0085b")).toBe("a b");
    expect(agentLabelFor("a\ufeffb")).toBe("a\ufeffb");
    expect(agentLabelFor("😀".repeat(30))).toBe("😀".repeat(30));
    expect(agentLabelFor("😀".repeat(31))).toBe(`${"😀".repeat(30)}…`);

    expect(tryAgentLink("codex", "dev-relay:1234", "Test")).toBeNull();
    expect(tryAgentLink("codex", "abc", "Test")).toBeNull();
    expect(tryAgentLink("codex", "abcd1234", "Fix [login]")).toBe(
      "[Fix (login)](askhuman://agent/codex:abcd1234)",
    );
    expect(agentLink("antigravity", "abcd1234", null)).toBe(
      "[session](askhuman://agent/antigravity:abcd1234)",
    );
    expect(agentHref("dsh", "abcd1234")).toBe("askhuman://agent/dsh:abcd1234");
    expect(agentKindLabel("dsh")).toBe("DeepSeek Harness");
    expect(isAgentRefId("a..b")).toBe(false);
  });

  it("does not allow backslash-escaped newlines or split multi-byte labels in findAgentRefs", () => {
    expect(findAgentRefs("[line one\\\nline two](askhuman://agent/codex:abcd1234)")).toEqual([]);
    const found = findAgentRefs("前\\中 [ok](askhuman://agent/codex:abcd1234) 和 [\\文](askhuman://agent/codex:1234)");
    expect(found.map((f) => [f.label, f.target.key])).toEqual([
      ["ok", "codex:abcd1234"],
      ["\\文", "codex:1234"],
    ]);
  });
});
