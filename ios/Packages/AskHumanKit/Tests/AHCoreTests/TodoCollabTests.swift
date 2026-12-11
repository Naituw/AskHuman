import XCTest
@testable import AHProtocol
@testable import AHCore

/// What a list row and a message's chips say of a todo Agents work on (docs/specs/todo-collaboration.md D3, D7, D17).
final class TodoCollabTests: XCTestCase {
    func testTheStandingsAreTheWordsTheMacUses() {
        XCTAssertEqual(TodoStanding(wire: "pending"), .pending)
        XCTAssertEqual(TodoStanding(wire: "claimed"), .claimed)
        XCTAssertEqual(TodoStanding(wire: "waiting"), .waiting)
        XCTAssertEqual(TodoStanding(wire: "done"), .done)
        XCTAssertEqual(TodoStanding(wire: "gone"), .gone)
    }

    func testAWordFromANewerMacIsNoStateAndSoIsNotHandedToThePage() {
        XCTAssertEqual(TodoStanding(wire: "paused"), .unknown)
        let refs = TodoRefs(macId: "mac", refs: [
            RefView(id: "a", state: "waiting"), RefView(id: "b", state: "paused"), RefView(id: "c", state: "gone"),
        ])
        XCTAssertEqual(refs.words, ["a": "waiting", "c": "gone"], "a chip with a state it cannot read has none")
        XCTAssertEqual(refs.standings["b"], .unknown)
    }

    func testOnlyTheTodosAMessageLinksToAreKnownAndOnlyByTheirKind() {
        let refs = TodoRefs(macId: "mac", refs: [
            RefView(id: "a", state: "pending", project: "p1"),
            RefView(kind: "pull-request", id: "b", state: "pending"),
        ])
        XCTAssertEqual(refs.macId, "mac")
        XCTAssertEqual(Set(refs.standings.keys), ["a"], "a kind this app does not know is skipped")
        XCTAssertFalse(refs.isEmpty)
        XCTAssertTrue(TodoRefs(macId: "mac", refs: []).isEmpty)
    }

    func testARowSaysWhoIsOnTheTodoOrWhatWaitsForThePerson() {
        XCTAssertEqual(TodoItem(id: "1", text: "x").status, .plain)
        XCTAssertEqual(TodoItem(id: "1", text: "x", claimedBy: "Cursor").status, .working(by: "Cursor"))
        XCTAssertEqual(TodoItem(id: "1", text: "x", reminderOnly: true).status, .reminder)
        XCTAssertEqual(
            TodoItem(id: "1", text: "x", claimedBy: "Cursor", waiting: true).status, .waiting(by: "Cursor"),
            "a question for the person comes before the claim"
        )
        XCTAssertEqual(TodoItem(id: "1", text: "x", waiting: true).status, .waiting(by: nil))
    }

    func testARowHasSomethingToShowBesidesItsTextWhenAnAgentIsOnItOrItHasAThread() {
        XCTAssertFalse(TodoItem(id: "1", text: "x").hasCollaboration)
        XCTAssertTrue(TodoItem(id: "1", text: "x", thread: 2).hasCollaboration)
        XCTAssertTrue(TodoItem(id: "1", text: "x", claimedBy: "Cursor").hasCollaboration)
        XCTAssertTrue(TodoItem(id: "1", text: "x", reminderOnly: true).hasCollaboration)
    }
}
