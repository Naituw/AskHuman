import { mount } from "@vue/test-utils";
import { ref } from "vue";
import { describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import SequentialPane from "./SequentialPane.vue";
import { PopupCtxKey, type PopupContext } from "./context";

function mountPane(whatsNext: boolean, markdown = false) {
  const options = [
    {
      text: "Run todo: ship the fix 【2 attachments】",
      recommended: false,
      todoId: "todo-1",
      todoText: "ship the fix",
      todoAttachments: [
        {
          id: "attachment-1",
          name: "one.txt",
          path: "/tmp/one.txt",
          sourcePath: "/tmp/one.txt",
          storage: "reference",
        },
        {
          id: "attachment-2",
          name: "two.txt",
          path: "/tmp/two.txt",
          sourcePath: "/tmp/two.txt",
          storage: "reference",
        },
      ],
    },
    { text: "Review logs", recommended: true },
  ];
  const ctx = {
    request: ref({ whatsNext, isMarkdown: markdown }),
    showQuestionHeader: ref(false),
    showDescription: ref(false),
    questionHeaderLabel: ref("Question"),
    qHeaderRef: ref<HTMLElement | null>(null),
    transitionName: ref("none"),
    onQuestionEntered: vi.fn(),
    current: ref(0),
    currentQuestion: ref({
      message: markdown ? "```mermaid\nflowchart TD\nA-->B\n```" : "",
      predefinedOptions: options,
    }),
    renderedHtml: ref(""),
    viewSource: ref(false),
    onContentClick: vi.fn(),
    chosenByQ: ref<string[][]>([[]]),
    verticalMode: ref(false),
    single: ref(false),
    selectOnly: ref(true),
    optionHotkey: vi.fn(() => null),
    toggle: vi.fn(),
    // The todo rows of a live queue carry the complete / delete actions and an add row.
    liveTodoOptions: ref(whatsNext),
    todoClaims: ref(new Map<string, string>()),
    todoDiscussions: ref(new Map([["todo-1", 3]])),
    isTodoCompleting: vi.fn(() => false),
    addedTodoId: ref<string | null>(null),
    liveTodoLayout: ref("whatsNext"),
    hasTodoList: ref(false),
    completingTodoIds: ref(new Set<string>()),
    confirmDeleteTodoId: ref<string | null>(null),
    submitting: ref(false),
    completeTodo: vi.fn(),
    undoCompleteTodo: vi.fn(),
    askDeleteTodo: vi.fn(),
    removeTodo: vi.fn(),
  } as unknown as PopupContext;

  return mount(SequentialPane, {
    global: {
      plugins: [i18n],
      provide: { [PopupCtxKey as symbol]: ctx },
      stubs: {
        AnswerComposer: true,
        MarkdownContent: {
          props: ["source"],
          template: '<div class="markdown-stub">{{ source }}</div>',
        },
        Transition: false,
      },
    },
  });
}

describe("SequentialPane todo badge", () => {
  it("marks only todo options in a whats-next request", () => {
    const wrapper = mountPane(true);
    const rows = wrapper.findAll(".option");
    expect(rows[0].get(".todo-option-badge").text()).toBe("TODO");
    expect(rows[0].text()).toContain("ship the fix");
    // Counts wrap with the task text, leaving the fixed badge and action columns alone.
    const counts = rows[0].get(".option-copy .todo-counts");
    expect(counts.findAll("[role=img]").map((icon) => icon.attributes("aria-label"))).toEqual([
      "Attachments · 2", "Discussion · 3",
    ]);
    expect(counts.attributes("data-find-skip")).toBeDefined();
    expect(rows[1].find(".todo-counts").exists()).toBe(false);
    expect(rows[0].text()).not.toContain("Run todo:");
    expect(rows[1].find(".todo-option-badge").exists()).toBe(false);
    // Only the todo row carries the complete / delete actions.
    expect(rows[0].findAll(".todo-acts button")).toHaveLength(2);
    expect(rows[1].find(".todo-acts").exists()).toBe(false);
  });

  it("localizes the todo badge in Chinese", () => {
    const previous = i18n.global.locale.value;
    i18n.global.locale.value = "zh";
    try {
      const wrapper = mountPane(true);
      expect(wrapper.findAll(".option")[0].get(".todo-option-badge").text()).toBe("待办");
      expect(wrapper.findAll(".todo-counts [role=img]").map((icon) => icon.attributes("title"))).toEqual([
        "附件 · 2", "讨论 · 3",
      ]);
    } finally {
      i18n.global.locale.value = previous;
    }
  });

  it("does not mark todo-id options outside whats-next", () => {
    const wrapper = mountPane(false);
    expect(wrapper.find(".todo-option-badge").exists()).toBe(false);
    expect(wrapper.find(".todo-acts").exists()).toBe(false);
    expect(wrapper.text()).toContain("Run todo: ship the fix");
  });

  it("routes Markdown questions through the shared Mermaid-capable component", () => {
    const wrapper = mountPane(false, true);
    expect(wrapper.get(".markdown-stub").text()).toContain("flowchart TD");
    expect(wrapper.find(".plain-body").exists()).toBe(false);
  });

  it("renders the handoff badge and command preview for Approve & Hand Off options", () => {
    const ctx = {
      request: ref({
        whatsNext: true,
        isMarkdown: false,
        whatsNextHandoff: { cmd: "claude --resume next", prompt: "ignored when cmd is set" },
      }),
      showQuestionHeader: ref(false),
      showDescription: ref(false),
      questionHeaderLabel: ref("Question"),
      qHeaderRef: ref<HTMLElement | null>(null),
      transitionName: ref("none"),
      onQuestionEntered: vi.fn(),
      current: ref(0),
      currentQuestion: ref({
        message: "What should we do next?",
        predefinedOptions: [
          { text: "Approve & Hand Off", recommended: false, handoff: true },
          { text: "End this turn", recommended: false },
        ],
      }),
      renderedHtml: ref(""),
      viewSource: ref(false),
      onContentClick: vi.fn(),
      chosenByQ: ref<string[][]>([[]]),
      verticalMode: ref(false),
      single: ref(false),
      selectOnly: ref(false),
      optionHotkey: vi.fn(() => null),
      toggle: vi.fn(),
      liveTodoOptions: ref(true),
      todoClaims: ref(new Map<string, string>()),
      todoDiscussions: ref(new Map<string, number>()),
      isTodoCompleting: vi.fn(() => false),
      addedTodoId: ref<string | null>(null),
      liveTodoLayout: ref("whatsNext"),
      hasTodoList: ref(false),
      completingTodoIds: ref(new Set<string>()),
      confirmDeleteTodoId: ref<string | null>(null),
      submitting: ref(false),
      completeTodo: vi.fn(),
      undoCompleteTodo: vi.fn(),
      askDeleteTodo: vi.fn(),
      removeTodo: vi.fn(),
    } as unknown as PopupContext;

    const wrapper = mount(SequentialPane, {
      global: {
        plugins: [i18n],
        provide: { [PopupCtxKey as symbol]: ctx },
        stubs: { AnswerComposer: true, MarkdownContent: true, Transition: false },
      },
    });
    const rows = wrapper.findAll(".option");
    expect(rows[0].classes()).toContain("handoff-option");
    expect(rows[0].get(".handoff-badge").text()).toBe("New session");
    expect(rows[0].get(".handoff-preview").text()).toBe("Runs: claude --resume next");
    expect(rows[1].find(".handoff-badge").exists()).toBe(false);
  });
});
