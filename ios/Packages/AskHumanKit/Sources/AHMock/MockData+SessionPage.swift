import Foundation
import AHCore
import AHProtocol

extension MockBackend.Scenario {
    public var isSessionPage: Bool {
        switch self {
        case .sessionPageMixed, .sessionPageNotesFirst, .sessionPageQuestionFirst, .sessionPageWebLimit, .sessionPageReading: true
        default: false
        }
    }
}

extension MockData {
    static let sessionPageDate = Date(timeIntervalSince1970: 1_796_112_000)
    static let sessionWords = ["Juniper", "Willow", "Maple", "Birch", "Plain", ""]

    static func sessionNote(_ number: Int, tall: Bool = false) -> InboxItem {
        let text = tall ? annotationsTallMessage : sessionWords[number - 1]
        var item = groupNote(number: number, mode: .interject, minutesAgo: 12 - number, text: text, now: sessionPageDate)
        if number == 5 { item.view!.ask!.isMarkdown = false }
        return item
    }

    static func sessionQuestion(strict: Bool = false, reading: Bool = false) -> InboxItem {
        let id = "req-session-question"
        let date = sessionPageDate
        let origin = sessionNote(1).view!
        let questions = (reading ? ["First choice", "Last choice"] : ["What should change?"]).map {
            QuestionView(text: $0, options: [OptionView(text: "Proceed", recommended: false)])
        }
        let view = RequestView(
            id: id, kind: "ask", createdAt: ms(date), agent: origin.agent, project: origin.project,
            sessionTitle: "Review the timeout", agentKey: origin.agentKey, source: "codex", contentHash: "h-" + id, escalated: strict,
            ask: AskView(isMarkdown: true, message: MessageView(text: "Cedar", files: []), questions: questions,
                         selectOnly: strict || reading, single: true, annotatable: !strict)
        )
        return items([(homeMacId, "Home MacBook Pro", view, true, 0)], now: date)[0]
    }

    #if DEBUG
    static func passageQuestion() -> InboxItem {
        var item = sessionQuestion()
        item.view!.ask!.message.text = (1...4).map { "Paragraph \($0). Review the pairing timeout and its proposed changes before answering." }.joined(separator: "\n\n")
        item.view!.ask!.questions = (1...6).map { index in
            QuestionView(text: "Passage \(index). Which part of the timeout review needs a change?",
                         options: [OptionView(text: "Keep the current behavior", recommended: false)])
        }
        return item
    }
    #endif

    static func sessionPageInbox(_ scenario: MockBackend.Scenario) -> [InboxItem] {
        let cards: [InboxItem]
        switch scenario {
        case .sessionPageNotesFirst: cards = [sessionNote(1)]
        case .sessionPageQuestionFirst: cards = [sessionQuestion(strict: true)]
        case .sessionPageWebLimit: cards = (1...4).map { sessionNote($0) }
        case .sessionPageReading: cards = [sessionNote(1, tall: true), sessionQuestion(reading: true)]
        default: cards = [sessionNote(1), sessionQuestion()]
        }
        return cards + items([(homeMacId, "Home MacBook Pro", migrationAsk(now: sessionPageDate), true, -3600)], now: sessionPageDate)
    }
}

extension MockBackend {
    public func admitSessionQuestion(withPlainBodies: Bool) {
        let cards = [MockData.sessionQuestion()] + (withPlainBodies ? [MockData.sessionNote(5), MockData.sessionNote(6)] : [])
        admitSessionCards(cards)
    }

    public func admitSessionNote(_ number: Int) { admitSessionCards([MockData.sessionNote(number)]) }

    #if DEBUG
    public func prepareRequestBoard() {
        let date = MockData.sessionPageDate
        let notes = [
            MockData.groupNote(number: 1, mode: .interject, minutesAgo: 11,
                               text: "收到，我先把 `PairingClient` 的超时分支梳理一遍，再回头看重试。", now: date),
            MockData.groupNote(number: 2, mode: .interject, minutesAgo: 5, text: """
                梳理完了，超时分支是这样的：

                - 直接抛出 `TimeoutError`，没有经过 `retry()` 包装
                - 两周前为了避免重复扣费，自动重试被去掉了，只在幂等的 `GET` 上保留
                """, now: date)
        ]
        var view = MockData.sessionQuestion().view!
        view.contentHash = "h-board-question"
        view.sessionTitle = "重构配对接口的超时处理"
        view.ask!.message.text = """
            结论：现在的行为是有意的，不是 bug。

            如果希望 `POST /pair` 也能在超时后重试，要先给它加幂等键，否则重试可能重复扣费。这是一个独立的改动，涉及客户端与服务端各一处。
            """
        view.ask!.questions = [QuestionView(text: "要现在加幂等键吗？", options: ["加，这一轮一起做掉", "加，但单独开一个改动", "先不加，保持现状"].map {
            OptionView(text: $0, recommended: false)
        })]
        state.inbox = notes + MockData.items([(MockData.homeMacId, "Home MacBook Pro", view, true, 0),
                                               (MockData.homeMacId, "Home MacBook Pro", MockData.migrationAsk(now: date.addingTimeInterval(-900)), true, -995)], now: date)
        refreshCounts()
        publish()
    }

    /// The original clocks put every note before Q. The registry puts notes 3 and 4 after it.
    public func setSessionBoundary(summaryOnly: Bool, legacy: Bool) {
        var question = MockData.sessionQuestion()
        if !legacy {
            let first = state.inbox.firstIndex { $0.requestId == "req-note-group-1" }!
            state.inbox[first].view!.sequence = 1
            question.view!.sequence = 2
        }
        if summaryOnly { question.view = nil }
        if let index = state.inbox.firstIndex(where: { $0.id == question.id }) {
            state.inbox[index].view = question.view
            publish()
        } else {
            admitSessionCards([question])
        }
    }

    public func admitBoundaryNote(_ number: Int, legacy: Bool) {
        var note = MockData.sessionNote(number)
        if !legacy { note.view!.sequence = UInt64(number) }
        admitSessionCards([note])
    }

    public func admitSecondSessionQuestion() {
        var question = MockData.sessionQuestion().view!
        question.id = "req-session-second"
        question.sequence = state.inbox.compactMap { $0.view?.sequence }.max().map { $0 + 1 }
        question.contentHash = "h-" + question.id
        question.sessionTitle = "Review the backoff"
        // Exercise a clock rollback on the registry-ordered peer, including absorption by Q2.
        question.createdAt += question.sequence == nil ? 120_000 : -1_800_000
        admitSessionCards(MockData.items([(MockData.homeMacId, "Home MacBook Pro", question, true, 120)], now: MockData.sessionPageDate))
    }

    public func prepareSessionProject() {
        let home = state.macs.firstIndex { $0.id == MockData.homeMacId }!
        state.macs[home].caps.answerTodos = true
        state.macs[home].caps.away = true
        holdsSubmissionAcknowledgements = true
        publish()
    }

    public func admitProjectQuestion(_ kind: String, holdList: Bool) {
        holdProjectList = holdList
        var item = MockData.sessionQuestion(strict: kind == "strict")
        switch kind {
        case "ordinary":
            item.view!.ask!.quickReplies = ["Proceed as planned"]
            item.view!.ask!.questions.append(QuestionView(text: "Any other details?", options: []))
        case "next": item.view!.ask!.whatsNext = true
        case "strict": break
        default: preconditionFailure("Unknown project question")
        }
        admitSessionCards([item])
    }

    public func admitSplitProjectQuestions() {
        var question = MockData.sessionQuestion().view!
        question.ask!.whatsNext = true
        var other = question
        other.id = "req-project-second"
        other.contentHash = "h-" + other.id
        admitSessionCards(MockData.items([(MockData.homeMacId, "Home MacBook Pro", question, true, 0),
                                         (MockData.homeMacId, "Home MacBook Pro", other, true, -30)],
                                        now: MockData.sessionPageDate))
    }

    public func setSessionNoteRoute(_ mode: String) {
        let index = state.inbox.firstIndex { $0.requestId == "req-note-group-1" }!
        state.inbox[index].view!.ask!.replyMode = mode
        publish()
    }

    public func releaseProjectList() {
        projectListRead!.resume()
        projectListRead = nil
    }

    public func holdSessionUpload(_ hold: (@Sendable () async -> Void)?) { beforeUploadReturns = hold }

    public func admitPassageQuestion() { admitSessionCards([MockData.passageQuestion()]) }

    public func admitHeldPassageNote(_ number: Int) {
        var item = MockData.sessionNote(number)
        item.view!.ask!.message.text = "Held passage \(number)"
        admitSessionCards([item])
    }
    #endif

    private func admitSessionCards(_ cards: [InboxItem]) {
        state.inbox.insert(contentsOf: cards, at: 0)
        refreshCounts()
        publish()
        for item in cards {
            eventOut.yield(.requestArrived(macId: item.macId, requestId: item.requestId, glowOnly: item.view?.isQuietNote == true))
        }
    }
}
