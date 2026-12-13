import XCTest
@testable import AHProtocol
@testable import AHStore
@testable import AHTransport
@testable import AHCore

/// Todos as a place Agents and the person work together (`docs/specs/todo-collaboration.md`), over the real gateway: an
/// Agent's CLI claims a todo, writes on its thread and asks a question on it; the phone reads the todo by the id a message
/// links to, writes a note, takes the claim away and turns "remind me only" on. The throwaway Mac's own `todos.json` is
/// filled and read through its CLI; an Agent is a CLI run that carries the environment of a Cursor conversation. Every
/// todo text here is made up.
///
///   AH_E2E_BIN=<installed AskHuman> AH_E2E_BROKER_DIR=ios/Tools/local-broker swift test --filter TodoCollabE2ETests
final class TodoCollabE2ETests: E2ECase {
    // MARK: helpers

    private func repository(_ name: String) throws -> URL {
        let url = mac.home.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: url.appendingPathComponent(".git"), withIntermediateDirectories: true)
        try "ref: refs/heads/main\n".write(to: url.appendingPathComponent(".git/HEAD"), atomically: true, encoding: .utf8)
        return url
    }

    /// `AskHuman todo …` as the person at the Mac's terminal.
    @discardableResult
    private func person(_ args: [String], in project: URL) async throws -> CmdResult {
        let result = try await mac.cli(["todo"] + args, cwd: project)
        XCTAssertEqual(result.status, 0, "\(args.joined(separator: " ")): \(result.stderr)")
        return result
    }

    /// `AskHuman todo …` as an Agent: a Cursor conversation of the given id. `refused` is for a command the Mac is to turn down.
    @discardableResult
    private func agent(_ session: String, _ args: [String], in project: URL, refused: Bool = false) async throws -> CmdResult {
        var env = mac.env
        env["CURSOR_AGENT"] = "1"
        env["CURSOR_CONVERSATION_ID"] = session
        let result = try await AHE2ETests.run(
            mac.environment.askHumanBinary, mac.selector + ["todo"] + args, env: env, cwd: project, timeout: 60
        )
        if refused {
            XCTAssertNotEqual(result.status, 0, "\(args.joined(separator: " ")) was meant to be refused: \(result.stdout)")
        } else {
            XCTAssertEqual(result.status, 0, "\(args.joined(separator: " ")): \(result.stderr)")
        }
        return result
    }

    private func macId() async throws -> String { try unwrap(await phone.state().macs.first?.id) }

    private func projectId(named name: String) async throws -> String {
        let all = try await phone.engine.todoProjects(macId: try await macId())
        return try XCTUnwrap(all.projects.first { $0.name == name }, "no project named \(name)").id
    }

    private func pending(_ projectId: String) async throws -> [TodoItem] {
        try await phone.engine.todoList(macId: try await macId(), projectId: projectId).pending
    }

    private func detail(_ todoId: String) async throws -> TodoDetail {
        try await phone.engine.todoDetail(macId: try await macId(), todoId: todoId)
    }

    @discardableResult
    private func write(
        _ project: String, _ op: String, todoId: String, text: String? = nil, on: Bool? = nil,
        file: StaticString = #filePath, line: UInt = #line
    ) async throws -> TodoAck {
        let ack = try await phone.engine.todoApply(
            macId: try await macId(),
            operation: TodoOperation(clientMsgId: UUID().uuidString, id: project, op: op, todoId: todoId, text: text, on: on)
        )
        XCTAssertEqual(ack.status, "ok", "\(op): \(ack.reason ?? "")", file: file, line: line)
        return ack
    }

    func testPickingATodoSendsALinkAndLeavesCompletionToTheAgent() async throws {
        try await pair()
        let project = try repository("hand-off")
        let file = project.appendingPathComponent("notes.txt")
        try "Fixture".write(to: file, atomically: true, encoding: .utf8)
        let text = "Write a migration guide for the internal database"
        try await person(["add", "-f", file.path, text], in: project)
        let projectId = try await projectId(named: "hand-off")
        let id = try unwrap(try await pending(projectId).first?.id)
        let ask = try mac.ask(["--whats-next"], cwd: project)
        let item = try await phone.request()
        _ = try await phone.engine.submitAnswer(
            macId: item.macId, requestId: item.requestId, action: "send", answers: [], todoIds: [id]
        )
        await assertFinishes(ask)
        let link = "[\(text.prefix(30))…](askhuman://todo/\(id))"
        XCTAssertTrue(ask.stdout.contains(link), ask.stdout)
        XCTAssertFalse(ask.stdout.contains(text))
        XCTAssertFalse(ask.stdout.contains("[files]"))
        var todo = try await detail(id)
        XCTAssertEqual(todo.state, "pending")

        let claimed = try await agent("worker", ["claim", link], in: project)
        XCTAssertTrue(claimed.stdout.contains(text), claimed.stdout)
        XCTAssertTrue(claimed.stdout.contains("notes.txt"), claimed.stdout)
        todo = try await detail(id)
        XCTAssertEqual(todo.state, "claimed")
        try await agent("worker", ["done", link], in: project)
        todo = try await detail(id)
        XCTAssertEqual(todo.state, "done")
    }

    // MARK: a link in a message

    /// A phone that reads todo links keeps them in the message and is told how each todo stands; the todo then opens by
    /// its id alone, with its thread, and follows what the Agent does to it.
    func testALinkToATodoComesWithHowItStandsAndOpensByItsId() async throws {
        try await pair()
        let project = try repository("omega")
        try await person(["add", "Write the migration guide"], in: project)
        let projectId = try await projectId(named: "omega")
        let todoId = try unwrap(try await pending(projectId).first?.id)
        let short = String(todoId.prefix(8))

        let link = "[the migration guide](askhuman://todo/\(todoId))"
        let ask = try mac.ask(["Please read \(link) before you answer.", "-q", "Shall I go on?", "-o", "Yes", "-o", "No"], cwd: project)
        let item = try await phone.request()
        let message = try unwrap(item.view?.ask?.message.text)
        XCTAssertTrue(message.contains("askhuman://todo/\(todoId)"), "the link stays a link for a phone that reads it: \(message)")
        XCTAssertEqual(item.view?.ask?.questions.first?.text, "Shall I go on?")
        XCTAssertEqual(item.view?.ask?.questions.first?.options.map(\.text), ["Yes", "No"])
        XCTAssertEqual(item.view?.refs, [RefView(id: todoId, state: "pending", project: projectId)])
        let caps = try unwrap(await phone.state().macs.first?.caps)
        XCTAssertTrue(caps.messageRefs, "the Mac announces that it serves links to todos")

        // A plain todo opens with nothing on its thread.
        var opened = try await detail(todoId)
        XCTAssertTrue(opened.found)
        XCTAssertEqual(opened.state, "pending")
        XCTAssertEqual(opened.text, "Write the migration guide")
        XCTAssertEqual(opened.project?.name, "omega")
        XCTAssertEqual(opened.project?.id, projectId)
        XCTAssertTrue(opened.thread.isEmpty)
        XCTAssertNil(opened.claimedBy)

        // An Agent takes it, writes on its thread and asks a question there.
        try await agent("sA", ["claim", short], in: project)
        opened = try await detail(todoId)
        XCTAssertEqual(opened.state, "claimed")
        XCTAssertNotNil(opened.claimedBy, "who is on it")
        XCTAssertGreaterThan(opened.claimUntilMs, UInt64(Date().timeIntervalSince1970 * 1000), "the lease runs on")
        let claimedRow = try unwrap(try await pending(projectId).first)
        XCTAssertNotNil(claimedRow.claimedBy, "the list says it too")

        try await agent("sA", ["note", short, "Started on", "the outline"], in: project)
        try await agent("sA", ["ask-later", short, "-q", "Which format?", "-o!", "Markdown", "-o", "PDF"], in: project)
        opened = try await detail(todoId)
        XCTAssertEqual(opened.thread.map(\.kind), ["note", "question"])
        XCTAssertEqual(opened.thread[0].text, "Started on the outline")
        XCTAssertFalse(opened.thread[0].human)
        XCTAssertEqual(opened.thread[1].text, "Which format?")
        XCTAssertEqual(opened.thread[1].options.map(\.text), ["Markdown", "PDF"])
        XCTAssertEqual(opened.thread[1].options.map(\.recommended), [true, false])
        XCTAssertNil(opened.thread[1].answer, "nobody has answered yet")
        XCTAssertEqual(opened.state, "waiting", "a question waits for the person: the Agent cannot go on")
        XCTAssertEqual(opened.threadTotal, 2)
        let waitingRow = try unwrap(try await pending(projectId).first)
        XCTAssertTrue(waitingRow.waiting)
        XCTAssertEqual(waitingRow.thread, 2)

        // ask-later delivers its own question card. Either it or the new message can arrive first.
        let followUp = "See \(link) again."
        let again = try mac.ask([followUp, "-q", "Anything else?", "-o", "No"], cwd: project)
        let views = await phone.requests(3).compactMap(\.view)
        let card = try unwrap(views.first { $0.ask?.questions.first?.text == "Which format?" })
        XCTAssertTrue(try unwrap(card.ask).message.text.contains(opened.text))
        XCTAssertEqual(card.ask?.questions.first?.options, [
            OptionView(text: "Markdown", recommended: true), OptionView(text: "PDF", recommended: false),
        ])
        XCTAssertTrue(card.refs.isEmpty)

        let second = try unwrap(views.first { $0.ask?.message.text == followUp })
        XCTAssertEqual(second.ask?.questions.first?.text, "Anything else?")
        XCTAssertEqual(second.ask?.questions.first?.options.map(\.text), ["No"])
        XCTAssertEqual(second.refs, [RefView(id: todoId, state: "waiting", project: projectId)])

        // The person writes a note on the thread from the phone; the Mac's own `todo show` has it.
        try await write(projectId, "note", todoId: todoId, text: "Use Markdown, please.")
        opened = try await detail(todoId)
        XCTAssertEqual(opened.thread.count, 3)
        XCTAssertTrue(opened.thread[2].human)
        XCTAssertEqual(opened.thread[2].text, "Use Markdown, please.")
        let shown = try await person(["show", short], in: project)
        XCTAssertTrue(shown.stdout.contains("Use Markdown, please."), shown.stdout)

        // Taking the claim away leaves the question (and so the waiting) where it was.
        try await write(projectId, "release", todoId: todoId)
        opened = try await detail(todoId)
        XCTAssertNil(opened.claimedBy)
        XCTAssertEqual(opened.claimUntilMs, 0)
        XCTAssertEqual(opened.state, "waiting")

        // "Remind me only" goes on and off.
        try await write(projectId, "remind", todoId: todoId, on: true)
        opened = try await detail(todoId)
        XCTAssertTrue(opened.reminderOnly)
        let reminderRow = try await pending(projectId)[0]
        XCTAssertTrue(reminderRow.reminderOnly)
        try await write(projectId, "remind", todoId: todoId, on: false)
        opened = try await detail(todoId)
        XCTAssertFalse(opened.reminderOnly)

        // Another Agent cannot take a todo that waits for the person's reply, but it may finish it; the finished todo still
        // opens, read only, with its thread and who finished it.
        let turnedDown = try await agent("sB", ["claim", short], in: project, refused: true)
        XCTAssertTrue((turnedDown.stderr + turnedDown.stdout).contains("Which format?"), "the refusal names the question")
        try await agent("sB", ["done", short], in: project)
        opened = try await detail(todoId)
        XCTAssertTrue(opened.found)
        XCTAssertEqual(opened.state, "done")
        XCTAssertGreaterThan(opened.doneAtMs, 0)
        XCTAssertNotNil(opened.doneBy, "who finished it")
        XCTAssertEqual(opened.thread.count, 3, "the thread stays with the finished todo")

        // A todo the Mac does not have is an answer, not an error.
        let missing = try await detail("no-such-todo")
        XCTAssertFalse(missing.found)
        XCTAssertEqual(missing.state, "gone")

        for cmd in [ask, again] { cmd.terminate() }
    }

    // MARK: a link in the history

    /// The exchange of a finished request keeps its todo links too, with the refs as they stand at the time of reading.
    func testAnExchangeOfTheHistoryComesWithRefsToo() async throws {
        try await pair()
        let project = try repository("sigma")
        try await person(["add", "Tidy the release notes"], in: project)
        let projectId = try await projectId(named: "sigma")
        let todoId = try unwrap(try await pending(projectId).first?.id)
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        let object: [String: Any] = [
            "id": "with-link", "timestampMs": now - 60_000, "project": project.path, "source": "E2E", "channel": "popup",
            "action": "send", "agentKind": "claude", "agentSessionId": "e2e-refs-session", "isMarkdown": true,
            "message": ["text": "See [the notes](askhuman://todo/\(todoId)) and [one that is gone](askhuman://todo/vanished).", "files": []],
            "questions": [["message": "Fine?", "predefinedOptions": [["text": "Yes", "recommended": false]]]],
            "answers": [["selectedOptions": ["Yes"], "images": [], "files": []]],
        ]
        let line = String(decoding: try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]), as: UTF8.self)
        try (line + "\n").write(to: mac.configDir.appendingPathComponent("history.jsonl"), atomically: true, encoding: .utf8)

        let id = try await macId()
        let exchange = try unwrap(try await phone.engine.sessionExchange(macId: id, id: "with-link"))
        XCTAssertTrue(exchange.message.contains("askhuman://todo/\(todoId)"), "the link stays a link: \(exchange.message)")
        XCTAssertEqual(
            exchange.refs,
            [RefView(id: todoId, state: "pending", project: projectId), RefView(id: "vanished", state: "gone")]
        )
        let page = try await phone.engine.sessionHistory(
            macId: id, agentKey: "claude:e2e-refs-session", beforeMs: Int64.max, beforeId: nil, limit: Wire.sessionHistoryPage
        )
        XCTAssertEqual(page.items.first?.refs, exchange.refs, "the page of the session says the same")
    }
}
