import { describe, expect, it } from "vitest";
import type { AgentMentionItem, TodoEntry } from "../../lib/types";
import {
  MENTION_QUERY_MAX,
  agentMentionDisplayTitle,
  agentMentionMeta,
  mentionEdit,
  mentionItemLink,
  mentionMatches,
  mentionRowText,
  mentionTokenBefore,
  unifiedMentionMatches,
} from "./todoMention";

const todo = (id: string, text: string): TodoEntry => ({ id, text, createdAtMs: 1 });

describe("the word an @ starts", () => {
  const at = (text: string, caret = text.length) => mentionTokenBefore(text, caret);

  it("opens on a lone @ and follows what is typed after it", () => {
    expect(at("@")).toEqual({ start: 0, query: "" });
    expect(at("@dra")).toEqual({ start: 0, query: "dra" });
    expect(at("look at @dra")).toEqual({ start: 8, query: "dra" });
  });

  it("opens at the start of a line, after white space, punctuation and CJK text", () => {
    expect(at("first line\n@x")).toEqual({ start: 11, query: "x" });
    expect(at("a\t@x")).toEqual({ start: 2, query: "x" });
    expect(at("(@x")).toEqual({ start: 1, query: "x" });
    expect(at('"@x')).toEqual({ start: 1, query: "x" });
    expect(at("请看@草稿")).toEqual({ start: 2, query: "草稿" });
    expect(at("see\u3000@x")).toEqual({ start: 4, query: "x" });
  });

  it("stays out of an address, where the @ belongs to a word", () => {
    expect(at("me@host")).toBeNull();
    expect(at("name.surname+tag@host.com")).toBeNull();
    expect(at("x_1@")).toBeNull();
    expect(at("a-b@c")).toBeNull();
  });

  it("is the last @ of the line the caret is at the end of", () => {
    expect(at("@one @two")).toEqual({ start: 5, query: "two" });
    expect(at("@one @two", 4)).toEqual({ start: 0, query: "one" });
    expect(at("@@")).toBeNull();
    expect(at("a @b@c")).toBeNull();
  });

  it("ends at white space, so a finished word offers nothing", () => {
    expect(at("@one ")).toBeNull();
    expect(at("@one\n")).toBeNull();
    expect(at("@one two")).toBeNull();
    expect(at("plain words")).toBeNull();
    expect(at("")).toBeNull();
  });

  it("never reads the inside of a link, a bracket or a parenthesis", () => {
    expect(at("[ping @bob](askhuman://todo/00000000-0000-4000-8000-000000000001)")).toBeNull();
    expect(at("[ping @bob")).toEqual({ start: 6, query: "bob" });
    expect(at("@fo(")).toBeNull();
    expect(at("@fo]")).toBeNull();
  });

  it("looks at the text before the caret only", () => {
    expect(at("@dra rest of it", 4)).toEqual({ start: 0, query: "dra" });
    expect(at("@dra rest of it", 5)).toBeNull();
    expect(at("abc @dra", 7)).toEqual({ start: 4, query: "dr" });
    expect(at("@x", -3)).toBeNull();
    expect(at("@x", 99)).toEqual({ start: 0, query: "x" });
  });

  it("gives up on a word too long to be a search", () => {
    expect(at(`@${"a".repeat(MENTION_QUERY_MAX)}`)?.query).toHaveLength(MENTION_QUERY_MAX);
    expect(at(`@${"a".repeat(MENTION_QUERY_MAX + 1)}`)).toBeNull();
    // Characters count, not UTF-16 units.
    expect(at(`@${"草".repeat(MENTION_QUERY_MAX)}`)?.query).toHaveLength(MENTION_QUERY_MAX);
    expect(at(`@${"😀".repeat(MENTION_QUERY_MAX)}`)).not.toBeNull();
  });

  it("counts positions in the field's own units after an astral character", () => {
    const text = "😀 @x";
    expect(at(text)).toEqual({ start: 3, query: "x" });
    expect(text.slice(at(text)!.start)).toBe("@x");
  });
});

describe("the todos an @ offers", () => {
  const todos = [
    todo("a", "Add a draft migration test"),
    todo("b", "Update the release notes"),
    todo("c", "补上草稿迁移测试"),
    todo("d", "  \n\nElide long sidebar paths\nin the middle"),
  ];

  it("offers every todo, in queue order, before anything is typed", () => {
    expect(mentionMatches(todos, "").map((t) => t.id)).toEqual(["a", "b", "c", "d"]);
  });

  it("keeps the todos whose words contain what was typed, whatever its case", () => {
    expect(mentionMatches(todos, "DRAFT").map((t) => t.id)).toEqual(["a"]);
    expect(mentionMatches(todos, "草稿").map((t) => t.id)).toEqual(["c"]);
    expect(mentionMatches(todos, "middle").map((t) => t.id)).toEqual(["d"]);
    expect(mentionMatches(todos, "e").map((t) => t.id)).toEqual(["a", "b", "d"]);
    expect(mentionMatches(todos, "zzz")).toEqual([]);
  });

  it("does not hand back the caller's array", () => {
    expect(mentionMatches(todos, "")).not.toBe(todos);
  });

  it("shows the first line that has words in it", () => {
    expect(mentionRowText(todos[0])).toBe("Add a draft migration test");
    expect(mentionRowText(todos[3])).toBe("Elide long sidebar paths");
    expect(mentionRowText(todo("e", "   "))).toBe("");
  });
});

describe("what takes the place of the @ word", () => {
  const link = "[Add a draft…](askhuman://todo/a)";

  it("writes the link in its place, with a space to carry on typing", () => {
    const text = "see @dr";
    const edit = mentionEdit(text, { start: 4, query: "dr" }, text.length, link);
    expect(edit).toEqual({ start: 4, end: text.length, insert: `${link} ` });
    expect(text.slice(0, edit.start) + edit.insert + text.slice(edit.end)).toBe(`see ${link} `);
  });

  it("does not double a space that follows already", () => {
    const text = "see @dr and more";
    const edit = mentionEdit(text, { start: 4, query: "dr" }, 7, link);
    expect(edit.insert).toBe(link);
    expect(text.slice(0, edit.start) + edit.insert + text.slice(edit.end)).toBe(`see ${link} and more`);
  });

  it("separates the link from a word that follows the caret", () => {
    const text = "@dr!";
    const edit = mentionEdit(text, { start: 0, query: "dr" }, 3, link);
    expect(text.slice(0, edit.start) + edit.insert + text.slice(edit.end)).toBe(`${link} !`);
  });

  it("keeps a line break after the word as the separator", () => {
    const text = "@dr\nnext";
    const edit = mentionEdit(text, { start: 0, query: "dr" }, 3, link);
    expect(edit.insert).toBe(link);
  });
});

describe("unified grouped @ mention (Agent sessions + todos)", () => {
  const agent = (overrides: Partial<AgentMentionItem> & { sessionId: string }): AgentMentionItem => ({
    kind: "codex",
    shortId: overrides.sessionId.slice(0, 8),
    ref: `[${overrides.title ?? "session"}](askhuman://agent/${overrides.kind ?? "codex"}:${overrides.shortId ?? overrides.sessionId.slice(0, 8)})`,
    title: null,
    state: "working",
    parentSessionId: null,
    supervisorSessionId: null,
    spawnLabel: null,
    cwd: null,
    lastActivity: 100,
    ...overrides,
  });

  const sampleAgents: AgentMentionItem[] = [
    agent({ sessionId: "self-sess", kind: "antigravity", title: "Lead orchestrator", state: "waiting", lastActivity: 500 }),
    agent({ sessionId: "child-ended", kind: "codex", title: "Child ended", state: "ended", parentSessionId: "self-sess", lastActivity: 900 }),
    agent({ sessionId: "child-active-old", kind: "claude", title: "Child older", state: "idle", supervisorSessionId: "self-sess", lastActivity: 200 }),
    agent({ sessionId: "child-active-new", kind: "cursor", title: "Child newer", state: "working", parentSessionId: "self-sess", lastActivity: 300, spawnLabel: "worker-ui" }),
    agent({ sessionId: "other-ended", kind: "pi", title: "Other ended", state: "ended", lastActivity: 999 }),
    agent({ sessionId: "other-active", kind: "dsh", title: "DeepSeek helper", state: "working", lastActivity: 150, cwd: "/work/askhuman" }),
  ];
  const sampleTodos = [todo("t1", "Ship desktop agent refs"), todo("t2", "Review release notes")];

  it("groups child sessions first, then other sessions, then todos; active before ended and newest first; excludes self on empty query", () => {
    const results = unifiedMentionMatches({
      todos: sampleTodos,
      agents: sampleAgents,
      currentSessionId: "self-sess",
      query: "",
    });
    expect(results.map((r) => [r.group, r.id])).toEqual([
      ["children", "cursor:child-active-new"],
      ["children", "claude:child-active-old"],
      ["children", "codex:child-ended"],
      ["sessions", "dsh:other-active"],
      ["sessions", "pi:other-ended"],
      ["todos", "t1"],
      ["todos", "t2"],
    ]);
  });

  it("includes asking session only when explicitly matched by query and filters by title, spawnLabel, kind label, and shortId", () => {
    expect(
      unifiedMentionMatches({
        todos: sampleTodos,
        agents: sampleAgents,
        currentSessionId: "self-sess",
        query: "orchestrator",
      }).map((r) => [r.group, r.id]),
    ).toEqual([["sessions", "antigravity:self-sess"]]);

    expect(
      unifiedMentionMatches({
        todos: sampleTodos,
        agents: sampleAgents,
        currentSessionId: "self-sess",
        query: "worker-ui",
      }).map((r) => r.id),
    ).toEqual(["cursor:child-active-new"]);

    expect(
      unifiedMentionMatches({
        todos: sampleTodos,
        agents: sampleAgents,
        currentSessionId: "self-sess",
        query: "deepseek harness",
      }).map((r) => r.id),
    ).toEqual(["dsh:other-active"]);

    expect(
      unifiedMentionMatches({
        todos: sampleTodos,
        agents: sampleAgents,
        currentSessionId: "self-sess",
        query: "child-en",
      }).map((r) => r.id),
    ).toEqual(["codex:child-ended"]);
  });

  it("formats display title, subtle metadata, and pointer-only link for sessions", () => {
    const titled = sampleAgents[3];
    expect(agentMentionDisplayTitle(titled)).toBe("Child newer");
    expect(agentMentionMeta(titled)).toBe("worker-ui");

    const cwdOnly = sampleAgents[5];
    expect(agentMentionMeta(cwdOnly)).toBe("askhuman");

    const untitled = agent({ sessionId: "abcd1234-5678", shortId: "abcd1234", spawnLabel: "docs-worker" });
    expect(agentMentionDisplayTitle(untitled)).toBe("docs-worker");
    expect(agentMentionMeta(untitled)).toBe("abcd1234");

    const bare = agent({ sessionId: "efgh5678-9999", shortId: "efgh5678" });
    expect(agentMentionDisplayTitle(bare)).toBe("efgh5678");

    expect(
      mentionItemLink({ kind: "agent", id: "cursor:child-active-new", group: "children", agent: titled }),
    ).toBe(titled.ref);
  });
});
