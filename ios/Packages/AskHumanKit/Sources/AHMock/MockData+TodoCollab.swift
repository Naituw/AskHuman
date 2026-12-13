import Foundation
import AHProtocol
import AHCore

/// What a sample Mac holds of a todo besides what its list says: the claim, the reminder mark and the thread
/// (docs/specs/todo-collaboration.md). The mock lays it over the lists it sends.
struct MockTodoCollab: Equatable {
    var claimedBy: String?
    var claimUntilMs: UInt64 = 0
    var reminderOnly = false
    var doneBy: String?
    var thread: [TodoThreadEntry] = []

    var waiting: Bool { thread.contains { $0.kind == "question" && $0.answer == nil } }
}

/// Sample todos on which Agents work and talk with the person, for the `todoCollab` scenario: the AskHuman project of
/// the Home MacBook Pro has a todo an Agent works on and asked about, one only an Agent works on, a reminder, one with a
/// note of the person's, and two finished ones, one by an Agent. A request of that Mac links to some of them.
extension MockData {
    public static let todoCollabWorking = "todo-ah-1"
    public static let todoCollabClaimed = "todo-ah-2"
    public static let todoCollabReminder = "todo-ah-3"
    public static let todoCollabNoted = "todo-ah-4"
    public static let todoCollabDoneByAgent = "todo-ah-d1"
    public static let todoCollabDonePlain = "todo-ah-d3"
    /// A todo the linking message names that the Mac does not have any more.
    public static let todoCollabGone = "todo-gone-1"

    static func todoCollabSample(now: Date) -> [String: MockTodoCollab] {
        func at(_ ago: TimeInterval) -> UInt64 { UInt64(max(0, now.addingTimeInterval(-ago).timeIntervalSince1970 * 1000)) }
        let lease = UInt64(max(0, now.addingTimeInterval(5_400).timeIntervalSince1970 * 1000))
        return [
            todoCollabWorking: MockTodoCollab(
                claimedBy: "Cursor", claimUntilMs: lease,
                thread: [
                    TodoThreadEntry(
                        id: "entry-1", atMs: at(3_000), by: "Cursor", kind: "note",
                        text: "I read the todo sync design first. The list page goes in before the detail page."
                    ),
                    TodoThreadEntry(
                        id: "entry-2", atMs: at(2_400), by: "Cursor", kind: "question",
                        text: "Should the todo tab keep the plain list, or become cards?",
                        options: [
                            TodoThreadOption(text: "Keep the plain list", recommended: true),
                            TodoThreadOption(text: "Cards"),
                        ],
                        answer: TodoThreadAnswer(atMs: at(1_800), human: true, selected: ["Keep the plain list"])
                    ),
                    TodoThreadEntry(
                        id: "entry-3", atMs: at(1_500), human: true, kind: "note",
                        text: "The sidebar of the Mac app does the same, copy its row."
                    ),
                    TodoThreadEntry(
                        id: "entry-4", atMs: at(600), by: "Cursor", kind: "question",
                        text: "The detail page needs a place for attachments. Show them as a row of chips, or leave them to the Mac?",
                        options: [
                            TodoThreadOption(text: "A row of chips"),
                            TodoThreadOption(text: "Leave them to the Mac", recommended: true),
                        ]
                    ),
                ]
            ),
            todoCollabClaimed: MockTodoCollab(claimedBy: "Claude Code", claimUntilMs: lease),
            todoCollabReminder: MockTodoCollab(reminderOnly: true),
            todoCollabNoted: MockTodoCollab(
                thread: [
                    TodoThreadEntry(
                        id: "entry-5", atMs: at(900), human: true, kind: "note",
                        text: "Colour of the separator is wrong only in dark mode, light mode is fine."
                    ),
                ]
            ),
            todoCollabDoneByAgent: MockTodoCollab(
                doneBy: "Cursor",
                thread: [
                    TodoThreadEntry(id: "entry-6", atMs: at(9_000), by: "Cursor", kind: "note", text: "Release notes are in docs/release/0.9.3.md."),
                    TodoThreadEntry(
                        id: "entry-7", atMs: at(8_000), by: "Cursor", kind: "question", text: "Mention the iOS beta in the notes?",
                        options: [TodoThreadOption(text: "Yes"), TodoThreadOption(text: "No")],
                        answer: TodoThreadAnswer(atMs: at(7_500), human: true, selected: ["Yes"], text: "One line is enough.")
                    ),
                ]
            ),
        ]
    }

    /// One request of the Home MacBook Pro whose message and question link to todos: one that waits for the person, one
    /// an Agent finished, one the Mac no longer has, and one only an Agent works on.
    static func todoCollabAsk(now: Date) -> RequestView {
        func link(_ label: String, _ id: String) -> String { "[\(label)](askhuman://todo/\(id))" }
        let message = [
            "## 待办里的进展",
            "",
            link("给 iOS 客户端补上待办页", todoCollabWorking) + " 我已经开始做了，现在卡在一个问题上，在这条待办的讨论里等你回复。",
            "",
            "- 已完成：" + link("整理 0.9.3 的发布说明", todoCollabDoneByAgent),
            "- 另一个 Agent 在做：" + link("把 todo-sync 的延迟说明写进 wiki", todoCollabClaimed),
            "- 已经不在这台 Mac 上：" + link("旧的待办", todoCollabGone),
        ].joined(separator: "\n")
        let project = todoAskHumanProject
        return RequestView(
            id: "req-todo-refs", kind: "ask", createdAt: ms(now.addingTimeInterval(-30)),
            agent: AgentRef(kind: "cursor", label: "Cursor"),
            project: ProjectRef(key: "proj-humaninloop", name: "HumanInLoop"), sessionTitle: "Report on the todos",
            source: "cursor", contentHash: hash("todo-refs"),
            ask: AskView(
                isMarkdown: true,
                message: MessageView(text: message, files: []),
                questions: [
                    QuestionView(text: "要我接着做 " + link("待办页", todoCollabWorking) + " 吗？", options: [
                        OptionView(text: "继续", recommended: true),
                        OptionView(text: "先停一下", recommended: false),
                    ]),
                ],
                selectOnly: false, single: false
            ),
            refs: [
                RefView(id: todoCollabWorking, state: "waiting", project: project),
                RefView(id: todoCollabDoneByAgent, state: "done", project: project),
                RefView(id: todoCollabClaimed, state: "claimed", project: project),
                RefView(id: todoCollabGone, state: "gone"),
            ]
        )
    }

    static func todoCollabInbox(now: Date) -> [InboxItem] {
        items([(homeMacId, "Home MacBook Pro", todoCollabAsk(now: now), true, -30)], now: now)
    }
}
