import UIKit

/// Brings what a search found into view by moving the scroll views the text is in.
@MainActor
enum FindScrolling {
    /// How far from the edges of the screen a hit must be to be left where it is.
    private static let margin: CGFloat = 44

    /// Moves every scroll view `view` is in, as far as it takes for `rect` (in the coordinates of `view`) to be in
    /// view. A hit that is comfortably in view stays where it is: stepping through the hits of one screenful scrolls nothing.
    static func reveal(_ rect: CGRect, in view: UIView) {
        var ancestor = view.superview
        while let parent = ancestor {
            if let scroll = parent as? UIScrollView, scroll.isScrollEnabled { reveal(view.convert(rect, to: scroll), in: scroll) }
            ancestor = parent.superview
        }
    }

    private static func reveal(_ target: CGRect, in scroll: UIScrollView) {
        let inset = scroll.adjustedContentInset
        var offset = scroll.contentOffset

        let visibleHeight = scroll.bounds.height - inset.top - inset.bottom
        if scroll.contentSize.height > visibleHeight + 1 {
            let top = offset.y + inset.top
            let bottom = offset.y + scroll.bounds.height - inset.bottom
            if target.minY < top + margin || target.maxY > bottom - margin {
                let lowest = -inset.top
                let highest = max(lowest, scroll.contentSize.height - scroll.bounds.height + inset.bottom)
                offset.y = min(highest, max(lowest, target.minY - inset.top - visibleHeight * 0.35))
            }
        }

        let visibleWidth = scroll.bounds.width - inset.left - inset.right
        if scroll.contentSize.width > visibleWidth + 1 {
            let left = offset.x + inset.left
            let right = offset.x + scroll.bounds.width - inset.right
            if target.minX < left + 16 || target.maxX > right - 16 {
                let lowest = -inset.left
                let highest = max(lowest, scroll.contentSize.width - scroll.bounds.width + inset.right)
                offset.x = min(highest, max(lowest, target.minX - inset.left - visibleWidth * 0.25))
            }
        }

        guard abs(offset.y - scroll.contentOffset.y) > 1 || abs(offset.x - scroll.contentOffset.x) > 1 else { return }
        scroll.setContentOffset(offset, animated: !UIAccessibility.isReduceMotionEnabled)
    }
}
