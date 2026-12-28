import Foundation

/// A navigation change can put another target under a stationary finger. Only moving the
/// finger again may start the next wait. It is still possible to drop without waiting.
public struct InboxAttachmentDrag {
    public enum Target: Equatable {
        case list
        case row(String)

        public var milliseconds: Int { self == .list ? 500 : 250 }
    }

    public static let edgeWidth: CGFloat = 32

    /// Suppress spring loading while more rows can scroll past the finger in this direction.
    public static func isScrolling(y: CGFloat, visible: CGRect, height: CGFloat) -> Bool {
        (y < visible.minY + 56 && visible.minY > 0) || (y > visible.maxY - 56 && visible.maxY < height)
    }

    public private(set) var waiting: Target?
    private var anchor = CGPoint.zero
    private var openedAt: CGPoint?

    public init() {}

    /// Restart the row timer when travelling through it, including on the way to a scroll edge.
    @discardableResult
    public mutating func aim(at target: Target?, point: CGPoint) -> Bool {
        if let openedAt {
            guard hypot(point.x - openedAt.x, point.y - openedAt.y) >= 4 else { return false }
            self.openedAt = nil
        }
        if target == waiting {
            guard case .row = target, hypot(point.x - anchor.x, point.y - anchor.y) > 8 else { return false }
        }
        waiting = target
        anchor = point
        return true
    }

    public mutating func cancelWait() { waiting = nil }

    public mutating func finishWait(for target: Target, hit: Target?, at point: CGPoint) -> Bool {
        guard waiting == target else { return false }
        waiting = nil
        guard hit == target else { return false }
        openedAt = point
        return true
    }
}
