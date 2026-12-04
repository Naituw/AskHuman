#if DEBUG
import UIKit

/// A mock-only UI-test fixture for a real UITextInput marked range, not a simulated text binding.
@MainActor
final class ArrivalCompositionProbe {
    private weak var view: UIView?
    private var expected: String?

    var inputLanguage: String? { view?.textInputMode?.primaryLanguage }

    func inspect(in window: UIWindow) -> String {
        if expected == nil, arm(in: window, identifier: nil, selection: NSRange(location: 5, length: 0)) == nil {
            return "waiting"
        }
        return sample == expected ? "preserved" : "changed"
    }

    func arm(in window: UIWindow, identifier: String?, selection: NSRange) -> String? {
        guard let field = ArrivalLayout.descendants(of: window).first(where: \.isFirstResponder),
              let input = field as? UITextInput, identifier == nil || identifier == field.accessibilityIdentifier else { return nil }
        view = field
        input.setMarkedText("ceshi", selectedRange: selection)
        expected = sample
        return expected
    }

    /// Read only the original responder. A replacement with identical text must fail this check.
    var sample: String? {
        guard let view, view.isFirstResponder, let input = view as? UITextInput,
              let mark = input.markedTextRange, let text = input.text(in: mark), text == "ceshi",
              let selected = input.selectedTextRange else { return nil }
        func offsets(_ range: UITextRange) -> String {
            "\(input.offset(from: input.beginningOfDocument, to: range.start))..\(input.offset(from: input.beginningOfDocument, to: range.end))"
        }
        return "\(text)@\(offsets(mark))/\(offsets(selected))"
    }
}
#endif
