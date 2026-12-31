import { computed, ref, shallowRef, type Ref } from "vue";
import type { Composer } from "vue-i18n";
import { popupRemoteTodosGet, todosList } from "../../lib/ipc";
import type { AskRequest, Question, TodoEntry } from "../../lib/types";
import type { useTodoActions } from "./useTodoActions";
import { LIVE_TODO_COLLAPSED_COUNT, refreshWhatsNextTodos, type LiveTodoLayout } from "./whatsNextTodos";

interface UsePopupTodosDeps {
  request: Readonly<Ref<AskRequest | null>>;
  questions: Readonly<Ref<Question[]>>;
  chosenByQ: Ref<string[][]>;
  projectPath: Readonly<Ref<string>>;
  current: Readonly<Ref<number>>;
  total: Readonly<Ref<number>>;
  verticalMode: Readonly<Ref<boolean>>;
  isNote: Readonly<Ref<boolean>>;
  isConfirm: Readonly<Ref<boolean>>;
  selectOnly: Readonly<Ref<boolean>>;
  isRemote: Readonly<Ref<boolean>>;
  remoteBodyReady: Readonly<Ref<boolean>>;
  requestId?: string;
  t: Composer["t"];
  getTodoActions: () => Pick<ReturnType<typeof useTodoActions>, "completingTodoIds" | "isTodoCompleting">;
}

export function usePopupTodos(deps: UsePopupTodosDeps) {
  const {
    request,
    questions,
    chosenByQ,
    projectPath,
    current,
    total,
    verticalMode,
    isNote,
    isConfirm,
    selectOnly,
    isRemote,
    remoteBodyReady,
    requestId,
    t,
    getTodoActions,
  } = deps;

  // The todo options of this question are the project's live queue (docs/specs/todo-list-actions.md D9–D10):
  // What's next, and a Stop confirmation of a project. The todos are rows of the question itself, so the folded
  // "Todos" section is not drawn for it, and the rows carry the complete / delete / add actions.
  const liveTodoOptions = computed(() => !!(request.value?.whatsNext || request.value?.todoQueue));
  const liveTodoLayout = computed<LiveTodoLayout>(() => (request.value?.whatsNext ? "whatsNext" : "stop"));
  // What the daemon made of a live queue's question: its options that carry no todo (the live todos go before or
  // between them).
  let liveStaticOptions: Question["predefinedOptions"] = [];

  // Load the project queue after the first render (todo-whats-next D7).
  // The origin Mac resolves remote claims. Local entries also have a lease deadline.
  type PopupTodo = TodoEntry & { claimedBy?: string | null; threadCount?: number };
  const todos = ref<PopupTodo[]>([]);
  const todoClaims = shallowRef(new Map<string, string>());
  // A remote list only includes the count, while local entries include the discussion itself.
  const todoDiscussions = computed(() =>
    new Map(todos.value.map((todo) => [todo.id, todo.thread?.length ?? todo.threadCount ?? 0])),
  );
  let claimDeadline: number | undefined;
  // Move claimed choices behind available ones before folding. Leave the project queue
  // (and the order used for mentions) intact.
  const todoChoices = computed(() => {
    const claims = todoClaims.value;
    if (!claims.size) return todos.value;
    return [...todos.value].sort((a, b) => Number(claims.has(a.id)) - Number(claims.has(b.id)));
  });
  // The queue has been read once. Until then the section (or the add row of a live queue) stays out, so it does not
  // flash in as an empty entry and then jump when the rows arrive.
  const todosLoaded = ref(false);
  const todosOpen = ref(false);
  // Whether a live queue (What's next / Stop) lists all todos instead of only the first LIVE_TODO_COLLAPSED_COUNT.
  const liveTodosExpanded = ref(false);
  const liveTodosCount = computed(() => todos.value.length);
  const liveTodosCanFold = computed(
    () => liveTodoOptions.value && todosLoaded.value && todos.value.length > LIVE_TODO_COLLAPSED_COUNT,
  );
  function toggleLiveTodosExpanded() {
    liveTodosExpanded.value = !liveTodosExpanded.value;
    applyTodos(todos.value);
  }
  // Picks become links in the last answer.
  const todoChosenIds = ref<string[]>([]);
  const todoChosenSnapshots = ref<Record<string, TodoEntry>>({});
  const todoChipsEnabled = computed(() => !isNote.value && !selectOnly.value);
  // Show the section after the last question, even for an empty queue so users can add a todo.
  // Live queues already show todos as options (docs/specs/todo-list-actions.md D7).
  const todoSectionVisible = computed(
    () =>
      todosLoaded.value &&
      !!projectPath.value &&
      !!request.value &&
      !isNote.value &&
      !liveTodoOptions.value &&
      (!request.value.message.development || !!request.value.message.development.testProfile) &&
      (verticalMode.value || current.value === total.value - 1)
  );
  // The pane being shown has a todo list with an add row for the request's project: ⌘T goes there instead of the Todos window.
  const hasTodoList = computed(
    () =>
      todosLoaded.value &&
      !!projectPath.value &&
      !!request.value &&
      !isConfirm.value &&
      (liveTodoOptions.value || todoSectionVisible.value)
  );
  const selectedTodos = computed(() =>
    todoChosenIds.value
      .map((id) => todoChosenSnapshots.value[id])
      .filter((todo): todo is TodoEntry => !!todo)
  );

  /** Forget the local pick of a todo (it is being completed or deleted): the section's, or the live option's. */
  function unpickTodo(id: string) {
    todoChosenIds.value = todoChosenIds.value.filter((x) => x !== id);
    delete todoChosenSnapshots.value[id];
    if (!liveTodoOptions.value) return;
    const option = questions.value[0]?.predefinedOptions.find((candidate) => candidate.todoId === id);
    if (option) chosenByQ.value[0] = (chosenByQ.value[0] ?? []).filter((text) => text !== option.text);
  }

  /**
   * Show the project's queue: the section's rows, or the live options of the question. Picks of todos that are gone
   * (completed, deleted, here or anywhere else) go with them.
   */
  function applyTodos(latest: PopupTodo[]) {
    todos.value = latest;
    const claims = new Map<string, string>();
    const now = Date.now();
    let deadline = Infinity;
    for (const { id, claim, claimedBy } of latest) {
      if (claim && claim.leaseUntilMs > now) {
        claims.set(id, claim.agentKind);
        deadline = Math.min(deadline, claim.leaseUntilMs);
      } else if (claimedBy) {
        claims.set(id, claimedBy);
      }
    }
    todoClaims.value = claims;
    // An expiring lease has no matching file-change event.
    window.clearTimeout(claimDeadline);
    if (deadline < Infinity) {
      claimDeadline = window.setTimeout(() => applyTodos(todos.value), deadline - now);
    }
    const asked = request.value;
    if (liveTodoOptions.value && asked) {
      const question = asked.questions[0];
      if (!question) return;
      const refreshed = refreshWhatsNextTodos(
        question.predefinedOptions,
        liveStaticOptions,
        todoChoices.value,
        chosenByQ.value[0] ?? [],
        t("popup.todos.optionPrefix"),
        (count) => t("common.attachmentBadge", { n: count }),
        liveTodoLayout.value,
        liveTodosExpanded.value,
        getTodoActions().completingTodoIds.value,
      );
      question.predefinedOptions = refreshed.options;
      chosenByQ.value[0] = refreshed.selectedOptions;
      return;
    }
    // External deletes/completions must also clear stale local selections.
    const liveIds = new Set(latest.map((todo) => todo.id));
    todoChosenIds.value = todoChosenIds.value.filter((id) => liveIds.has(id));
    for (const id of Object.keys(todoChosenSnapshots.value)) {
      if (!liveIds.has(id)) delete todoChosenSnapshots.value[id];
    }
  }

  let todoLoadGeneration = 0;
  async function loadTodos() {
    if (!projectPath.value || !request.value) return;
    const generation = ++todoLoadGeneration;
    try {
      let latest: PopupTodo[];
      if (isRemote.value) {
        const reqId = requestId ?? request.value.id;
        if (!reqId || !remoteBodyReady.value) return;
        const remoteList = await popupRemoteTodosGet(reqId);
        if (generation !== todoLoadGeneration) return;
        latest = (remoteList.pending ?? []).map((item) => ({
          id: item.id,
          text: item.text,
          createdAtMs: item.createdAtMs,
          claimedBy: item.claimedBy,
          threadCount: item.thread,
          attachments: item.att
            ? Array.from({ length: item.att }, (_, idx) => ({
                id: `${item.id}-${idx}`,
                name: "",
                path: "",
                sourcePath: "",
                storage: "managed" as const,
                size: 0,
                isImage: false,
                available: false,
              }))
            : undefined,
        }));
      } else {
        latest = await todosList(projectPath.value);
        if (generation !== todoLoadGeneration) return;
      }
      applyTodos(latest);
      todosLoaded.value = true;
    } catch {
      /* Leave the list empty if the command or remote host is unavailable. */
    }
  }

  function toggleTodo(id: string) {
    // A todo that is being completed is no choice any more.
    if (!todoChipsEnabled.value || getTodoActions().isTodoCompleting(id)) return;
    const i = todoChosenIds.value.indexOf(id);
    if (i >= 0) {
      todoChosenIds.value.splice(i, 1);
      delete todoChosenSnapshots.value[id];
    } else {
      const todo = todos.value.find((entry) => entry.id === id);
      if (!todo) return;
      todoChosenSnapshots.value[id] = {
        ...todo,
        attachments: (todo.attachments ?? []).map((attachment) => ({ ...attachment })),
      };
      todoChosenIds.value.push(id);
    }
  }

  function seedStaticOptions(req: AskRequest | null) {
    const liveQuestion = req?.whatsNext || req?.todoQueue ? req.questions[0] : null;
    liveStaticOptions = liveQuestion
      ? liveQuestion.predefinedOptions.filter((option) => !option.todoId)
      : [];
  }

  function resetQueue() {
    window.clearTimeout(claimDeadline);
    todoClaims.value = new Map();
    todos.value = [];
    todosLoaded.value = false;
    todosOpen.value = false;
    liveTodosExpanded.value = false;
  }

  function resetPicks() {
    todoChosenIds.value = [];
    todoChosenSnapshots.value = {};
  }

  function dispose() {
    todoLoadGeneration++;
    window.clearTimeout(claimDeadline);
  }

  return {
    todos,
    todoChoices,
    todoClaims,
    todoDiscussions,
    todosOpen,
    todoChosenIds,
    todoChipsEnabled,
    todoSectionVisible,
    toggleTodo,
    liveTodoOptions,
    liveTodosCanFold,
    liveTodosExpanded,
    liveTodosCount,
    toggleLiveTodosExpanded,
    liveTodoLayout,
    hasTodoList,
    unpickTodo,
    todosLoaded,
    selectedTodos,
    applyTodos,
    loadTodos,
    seedStaticOptions,
    resetQueue,
    resetPicks,
    dispose,
  };
}
