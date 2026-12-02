@testable import AHCore

extension NoteVisit {
    init(opener: InboxItem, inbox: [InboxItem] = []) {
        let projection = projectNoteGroups([opener] + inbox.filter { $0.id != opener.id }) { _ in false }
        self.init(opener: opener, row: projection.rowByMemberID[opener.id]!)
    }

    @discardableResult
    mutating func reconcile(
        inbox: [InboxItem], removedForNow: Set<String>, filled: (String) -> Bool
    ) -> NoteVisitDelta {
        let live = inbox.filter { !removedForNow.contains($0.id) }
        let projection = projectRequestPages(live, includeQuestions: false, finishedIDs: terminalIDs) { _ in false }
        return reconcile(projection: projection, filled: filled)
    }
}
