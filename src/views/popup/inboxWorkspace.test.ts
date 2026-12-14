import { describe, expect, it, vi } from "vitest";
import { compactList, workspaceTitleDrag } from "./inboxWorkspace";
import { groupPages } from "./requestPageProjection";
import { awayReport, note, permission, question, PROJECT } from "./pageProjection.testkit";

it("keeps the same title and mini preview before and after a remote message arrives", () => {
  const item = note("a", 1);
  if (item.interaction.type !== "ask") throw new Error("Expected an ask interaction");
  const preview = "首页 Home 甲<br>乙 List<T>";
  for (const bodyState of ["loading", "ready"]) {
    item.origin = { kind: "remote", hostId: "mac", hostName: "Studio", originProjectKey: PROJECT,
      displayProject: "App", originRequestId: "a", popupKind: "note", bodyState };
    item.interaction.request.message.text = bodyState === "loading" ? preview : "首页<br>Home `甲<br>乙` List<T>";
    const { projects } = groupPages([item], [PROJECT], null, { visited: new Set(), drafts: new Set(), secondary: new Set() });
    expect(compactList(projects, new Set()).rows[0]).toMatchObject({ title: preview, body: preview });
  }
});

it("counts a mixed page once, groups later notes and keeps permission prompts separate", () => {
  const { projects } = groupPages([
    note("a", 1), note("b", 2), question("q", 3), note("c", 4), awayReport("d", 5), permission("p", 6),
  ], [PROJECT], null, { visited: new Set(), drafts: new Set(), secondary: new Set() });
  const list = compactList(projects, new Set());
  expect([list.pending, list.notes]).toEqual([2, 1]);
  expect(list.rows.map(row => row.members)).toEqual([["a", "b", "q"], ["c", "d"], ["p"]]);
});

function fixture(area = "workspace-heading") {
  const root = document.createElement("div");
  root.innerHTML = `<div class="${area}"><header><button><strong>Title</strong></button></header></div><button>Answer</button>`;
  const [title, answer] = root.querySelectorAll("button");
  title.setPointerCapture = vi.fn();
  title.releasePointerCapture = vi.fn();
  const start = vi.fn(), click = vi.fn();
  root.addEventListener("pointerdown", workspaceTitleDrag(start));
  root.addEventListener("click", click);
  function pointer(el: Element, type: string, screenX = 0) {
    el.dispatchEvent(new MouseEvent(type, { bubbles: true, screenX, buttons: 1, detail: 1 }));
  }
  return { root, title, answer, start, click, pointer };
}

describe("workspace title buttons", () => {
  it("keeps the button click on small movements and ignores content controls", () => {
    const { title, answer, start, click, pointer } = fixture();
    pointer(title.firstElementChild!, "pointerdown");
    pointer(title, "pointermove", 3);
    pointer(title, "lostpointercapture");
    pointer(title, "click");
    pointer(answer, "pointerdown");
    pointer(answer, "pointermove", 20);
    pointer(answer, "click");
    expect(start).not.toHaveBeenCalled();
    expect(click).toHaveBeenCalledTimes(2);
  });

  it.each(["workspace-heading", "host-notice", "compact-inbox"])("moves once and consumes only the drag click in %s", area => {
    const { title, start, click, pointer } = fixture(area);
    pointer(title.firstElementChild!, "pointerdown");
    pointer(title, "pointermove", 4);
    pointer(title, "pointermove", 10);
    pointer(title, "lostpointercapture");
    pointer(title, "click");
    expect(start).toHaveBeenCalledOnce();
    expect(title.releasePointerCapture).toHaveBeenCalledOnce();
    expect(click).not.toHaveBeenCalled();
    pointer(title, "pointerdown");
    pointer(title, "click");
    expect(click).toHaveBeenCalledOnce();
  });

  it("allows keyboard activation and a fresh press when native dragging takes the release", () => {
    const { title, click, pointer } = fixture();
    pointer(title, "pointerdown");
    pointer(title, "pointermove", 8);
    title.click();
    pointer(title, "pointerdown");
    pointer(title, "pointermove", 8);
    pointer(title, "pointerdown");
    pointer(title, "click");
    expect(click).toHaveBeenCalledTimes(2);
  });
});
