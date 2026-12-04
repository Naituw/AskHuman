import Foundation
import AHCore
import AHProtocol

// Frozen projection from before request pages. Keep it independent of the production classifier and ordering.
enum NotesPageOracle {
    struct Row: Equatable {
        let members: [InboxItem]
        let anchor: InboxItem
        let newest: InboxItem
        let unread: Bool
        let hasDraft: Bool
        let isSending: Bool
        let hasFailure: Bool

        init(_ row: RequestPageRow) {
            members = row.members
            anchor = row.anchor
            newest = row.newest
            unread = row.unread
            hasDraft = row.hasDraft
            isSending = row.isSending
            hasFailure = row.hasFailure
        }

        fileprivate init(members: [InboxItem], hasDraft: (InboxItem) -> Bool) {
            self.members = members.sorted { ($0.summary.createdAt, $0.requestId) < ($1.summary.createdAt, $1.requestId) }
            anchor = self.members[0]
            newest = self.members[members.count - 1]
            unread = members.contains(where: \.unread)
            self.hasDraft = members.contains(where: hasDraft)
            var sending = false
            var failed = false
            for member in members {
                switch member.noteReplyRejection == nil ? member.state : .pending {
                case .sending: sending = true
                case .failed: failed = true
                case .pending: break
                }
            }
            isSending = sending
            hasFailure = failed
        }
    }

    struct Projection: Equatable {
        let rows: [Row]
        let rowByMemberID: [String: Row]

        init(_ value: RequestPageProjection) {
            rows = value.rows.map(Row.init)
            rowByMemberID = value.rowByMemberID.mapValues(Row.init)
        }

        fileprivate init(rows: [Row], rowByMemberID: [String: Row]) {
            self.rows = rows
            self.rowByMemberID = rowByMemberID
        }
    }

    private struct Key: Hashable {
        let macId: String
        let projectKey: String
        let agentKind: String
        let sessionId: String

        init?(_ item: InboxItem) {
            guard item.view?.ask?.isNote == true, item.hasProject,
                  let agentKey = item.view?.agentKey, let colon = agentKey.firstIndex(of: ":") else { return nil }
            let kind = agentKey[..<colon]
            let session = agentKey[agentKey.index(after: colon)...]
            guard !kind.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  !session.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            macId = item.macId
            projectKey = item.summary.project.key
            agentKind = String(kind)
            sessionId = String(session)
        }
    }

    static func project(_ items: [InboxItem], hasDraft: (InboxItem) -> Bool) -> Projection {
        enum RowKey: Hashable {
            case request(String)
            case session(Key)
        }
        let groups = Dictionary(grouping: items) { item in
            Key(item).map(RowKey.session) ?? .request(item.id)
        }
        var rowByMemberID: [String: Row] = [:]
        for members in groups.values {
            let row = Row(members: members, hasDraft: hasDraft)
            for member in members { rowByMemberID[member.id] = row }
        }
        let rows = items.compactMap { item -> Row? in
            guard let row = rowByMemberID[item.id], row.anchor.id == item.id else { return nil }
            return row
        }
        return Projection(rows: rows, rowByMemberID: rowByMemberID)
    }
}
