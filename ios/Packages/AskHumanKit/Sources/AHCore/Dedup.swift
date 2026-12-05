import Foundation
import AHProtocol

/// Remembers recently seen message ids (at most `Wire.dedupWindowCount`, at most
/// `Wire.dedupWindowSecs` old) so a message delivered twice is handled once.
struct DedupWindow {
    private var order: [(id: String, at: Date)] = []
    private var seen: Set<String> = []

    /// `true` when `id` is new; fails closed when the unexpired table is full so flooding cannot
    /// evict active message ids.
    mutating func insert(_ id: String, now: Date) -> Bool {
        guard !id.isEmpty, id.utf8.count <= 64 else { return false }
        while let first = order.first,
              now.timeIntervalSince(first.at) > TimeInterval(Wire.dedupWindowSecs) {
            seen.remove(first.id)
            order.removeFirst()
        }
        guard !seen.contains(id) else { return false }
        guard seen.count < Wire.dedupWindowCount else { return false }
        seen.insert(id)
        order.append((id, now))
        return true
    }
}
